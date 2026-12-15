mod input;

use super::minimap::MinimapPeek;
use crate::{
    disk::Request,
    map::{LodBlock, Rect64},
};
use egui::{Context, CursorIcon, Id, PointerButton, Pos2, Rect, Ui, Vec2, pos2};
use fs_index::{EntryId, GlobalEntryId as Key, VolumeId, VolumeIndex as Index};
use std::time::Duration;
use ui_kit::{
    layers,
    motion::{
        SoftClock, ViewportMotion, clamp_center, request_repaint_after_if_visible,
        request_repaint_if_visible,
    },
    theme,
};

/// Upper `f64` safety guard; actual zoom stops naturally once a single indivisible file fills the
/// entire viewport window.
pub(crate) const HARD_ZOOM_LIMIT: f64 = 1e9;
const PINCH_SNAP_TO_ONE: f32 = 1.04;
const PINCH_SETTLE_DELAY: f64 = 0.065;
const TRACKPAD_SETTLE_DELAY: f64 = 0.065;
const KEY_ZOOM_STEP: f32 = 1.45;
const KEY_PAN_BASE_SPEED: f32 = 0.65;
const KEY_PAN_MAX_SPEED: f32 = 1.85;
const KEY_PAN_RAMP_SECS: f32 = 0.42;

const TREEMAP_CAMERA_CMD_KEY: &str = "folira-treemap-camera-cmds";
const TREEMAP_ZOOMED_KEY: &str = "folira-treemap-is-zoomed";

/// Pure-keyboard camera commands queued by `src/app/navigation/treemap.rs` and consumed by
/// `Panel::Map` on the next paint pass.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CameraCommand {
    ZoomStep(f32),
    Frame(Pos2, f32),
    Reset,
    FollowBlock(EntryId),
    KeyPan { dir: Vec2, dt: f32 },
    KeyPanRelease,
}

pub(crate) fn push_camera_command(ctx: &Context, cmd: CameraCommand) {
    let key = Id::new(TREEMAP_CAMERA_CMD_KEY);
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<CameraCommand>>(key)
            .push(cmd);
    });
}

#[must_use]
pub(crate) fn is_zoomed(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(TREEMAP_ZOOMED_KEY)))
        .unwrap_or(false)
}

fn take_camera_commands(ctx: &Context) -> Vec<CameraCommand> {
    let key = Id::new(TREEMAP_CAMERA_CMD_KEY);
    ctx.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Vec<CameraCommand>>(key)))
}

/// Immutable per-frame affine view mapping between `1x` canvas-local coordinates (`[0..W] x [0..H]`)
/// and live screen coordinates inside `bounds`, backed by `f64` center/zoom so deep zooms up to
/// single-file fill (`10^6x+`) stay sub-pixel stable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CameraView {
    pub bounds: Rect,
    pub center: Pos2,
    pub zoom: f32,
    center_f64: (f64, f64),
    zoom_f64: f64,
}

impl CameraView {
    #[must_use]
    pub(crate) fn from_motion(bounds: Rect, motion: &ViewportMotion) -> Self {
        let center_f64 = motion.center_f64();
        let zoom_f64 = motion.zoom_f64();
        Self {
            bounds,
            center: pos2(center_f64.0 as f32, center_f64.1 as f32),
            zoom: zoom_f64 as f32,
            center_f64,
            zoom_f64,
        }
    }

    #[must_use]
    pub(crate) fn identity(bounds: Rect) -> Self {
        Self {
            bounds,
            center: pos2(0.5, 0.5),
            zoom: 1.0,
            center_f64: (0.5, 0.5),
            zoom_f64: 1.0,
        }
    }

    #[must_use]
    pub(crate) fn zoom_f64(self) -> f64 {
        self.zoom_f64
    }

    #[must_use]
    pub(crate) fn with_center(mut self, center: Pos2) -> Self {
        self.center = center;
        self.center_f64 = (f64::from(center.x), f64::from(center.y));
        self
    }

    #[must_use]
    pub(crate) fn is_identity(self) -> bool {
        (self.zoom_f64 - 1.0).abs() < 1e-4
            && (self.center_f64.0 - 0.5).abs() < 1e-4
            && (self.center_f64.1 - 0.5).abs() < 1e-4
    }

    /// Map a point in `1x` canvas-local coordinates (`[0..W] x [0..H]`) to screen-local coordinates.
    #[must_use]
    pub(crate) fn canvas_to_screen_local(self, p_local: Pos2) -> Pos2 {
        self.canvas_f64_to_screen_local(f64::from(p_local.x), f64::from(p_local.y))
    }

    #[must_use]
    fn canvas_f64_to_screen_local(self, px: f64, py: f64) -> Pos2 {
        let sx = f64::from(self.bounds.width());
        let sy = f64::from(self.bounds.height());
        let x = (px - self.center_f64.0 * sx) * self.zoom_f64 + 0.5 * sx;
        let y = (py - self.center_f64.1 * sy) * self.zoom_f64 + 0.5 * sy;
        pos2(x as f32, y as f32)
    }

    /// Map a point in `1x` canvas-local coordinates directly to screen coordinates.
    #[must_use]
    pub(crate) fn canvas_to_screen(self, p_local: Pos2) -> Pos2 {
        let local = self.canvas_to_screen_local(p_local);
        pos2(self.bounds.min.x + local.x, self.bounds.min.y + local.y)
    }

    /// Map a `1x` canvas-local rect directly into screen coordinates.
    #[must_use]
    pub(crate) fn rect_to_screen(self, r_local: Rect) -> Rect {
        Rect::from_min_max(
            self.canvas_to_screen(r_local.min),
            self.canvas_to_screen(r_local.max),
        )
    }

    /// Map a high-precision `f64` `1x` canvas-local rect into screen coordinates.
    #[must_use]
    pub(crate) fn rect64_to_screen(self, r: Rect64) -> Rect {
        let min_l = self.canvas_f64_to_screen_local(r.min_x, r.min_y);
        let max_l = self.canvas_f64_to_screen_local(r.max_x, r.max_y);
        Rect::from_min_max(
            pos2(self.bounds.min.x + min_l.x, self.bounds.min.y + min_l.y),
            pos2(self.bounds.min.x + max_l.x, self.bounds.min.y + max_l.y),
        )
    }

    /// Inverse map from screen position to `1x` `f64` canvas-local coordinates.
    #[must_use]
    pub(crate) fn screen_to_canvas_f64(self, screen: Pos2) -> (f64, f64) {
        let sx = f64::from(self.bounds.width());
        let sy = f64::from(self.bounds.height());
        let inv = 1.0 / self.zoom_f64.max(0.5);
        let x = (f64::from(screen.x) - f64::from(self.bounds.min.x) - 0.5 * sx) * inv
            + self.center_f64.0 * sx;
        let y = (f64::from(screen.y) - f64::from(self.bounds.min.y) - 0.5 * sy) * inv
            + self.center_f64.1 * sy;
        (x, y)
    }

    /// Inverse map from screen position to `1x` canvas-local coordinates.
    #[must_use]
    pub(crate) fn screen_to_canvas_local(self, screen: Pos2) -> Pos2 {
        let (x, y) = self.screen_to_canvas_f64(screen);
        pos2(x as f32, y as f32)
    }

    /// Convert a screen position inside `bounds` into normalized `[0..1]^2` coordinates.
    #[must_use]
    pub(crate) fn screen_to_norm(self, screen: Pos2) -> Pos2 {
        pos2(
            ((screen.x - self.bounds.min.x) / self.bounds.width().max(1.)).clamp(0., 1.),
            ((screen.y - self.bounds.min.y) / self.bounds.height().max(1.)).clamp(0., 1.),
        )
    }

    /// Visible viewport rectangle in normalized `[0..1]^2` canvas space.
    #[must_use]
    pub(crate) fn view_rect_norm(self) -> Rect {
        let half = 0.5 / self.zoom_f64.max(0.5);
        Rect::from_min_max(
            pos2(
                (self.center_f64.0 - half) as f32,
                (self.center_f64.1 - half) as f32,
            ),
            pos2(
                (self.center_f64.0 + half) as f32,
                (self.center_f64.1 + half) as f32,
            ),
        )
    }

    /// Visible viewport rectangle in `1x` `f64` canvas-local coordinates (`[0..W] x [0..H]`).
    #[must_use]
    pub(crate) fn visible_canvas_rect64(self) -> Rect64 {
        let half = 0.5 / self.zoom_f64.max(0.5);
        let sx = f64::from(self.bounds.width());
        let sy = f64::from(self.bounds.height());
        Rect64 {
            min_x: ((self.center_f64.0 - half) * sx).clamp(0.0, sx),
            min_y: ((self.center_f64.1 - half) * sy).clamp(0.0, sy),
            max_x: ((self.center_f64.0 + half) * sx).clamp(0.0, sx),
            max_y: ((self.center_f64.1 + half) * sy).clamp(0.0, sy),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct RootId {
    volume: VolumeId,
    instance: u64,
    root: EntryId,
}

impl RootId {
    fn from_disk(disk: &Request) -> Self {
        Self {
            volume: disk.volume,
            instance: disk.instance,
            root: disk.root.id,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DirectSource {
    Pinch,
    TrackpadPan,
    KeyPan,
}

#[derive(Clone, Copy)]
pub(super) enum PanDrag {
    Pending {
        button: PointerButton,
        origin: Pos2,
        start_time: f64,
    },
    Active {
        button: PointerButton,
        last_pos: Pos2,
        last_time: f64,
        last_move_time: f64,
        vel: Vec2,
        peak_vel: Vec2,
        peak_time: f64,
    },
}

#[derive(Clone, Copy, Default)]
pub(super) struct TrackpadMomentum {
    pub last_time: f64,
    pub last_speed_px: f32,
    pub vel_canvas: Vec2,
    pub rebounding: bool,
    pub rebound_dir: Vec2,
}

#[derive(Clone)]
pub(super) struct ViewportState {
    pub(super) motion: ViewportMotion,
    last_root: Option<RootId>,
    last_selected: Option<Key>,
    pub(super) direct_source: Option<DirectSource>,
    pub(super) last_direct_time: f64,
    pub(super) trackpad: TrackpadMomentum,
    key_pan_hold: f32,
    key_pan_vel: Vec2,
    pub(super) pan_drag: Option<PanDrag>,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self {
            motion: ViewportMotion::new(HARD_ZOOM_LIMIT),
            last_root: None,
            last_selected: None,
            direct_source: None,
            last_direct_time: -10.0,
            trackpad: TrackpadMomentum::default(),
            key_pan_hold: 0.0,
            key_pan_vel: Vec2::ZERO,
            pan_drag: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PanPhase {
    Idle,
    Active,
    JustEnded,
}

/// Output from stepping the Treemap viewport camera for one frame.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CameraStep {
    pub view: CameraView,
    /// Zoomed view snapshot from the previous folder root, handed into `TreemapScene` so
    /// Drill-In / Drill-Out flies seamlessly from the exact zoomed pixels without flashing to `1x`.
    pub drill_handoff: Option<CameraView>,
    pub pan: PanPhase,
    /// True while any camera zoom, pan, or coast animation is moving (suppresses hover tooltips).
    pub navigating: bool,
    /// Whether the minimap HUD should be shown (`zoom > 1.02` or flying toward zoomed target).
    pub show_minimap: bool,
}

impl CameraStep {
    #[must_use]
    pub(crate) fn pan_active(self) -> bool {
        self.pan == PanPhase::Active
    }

    #[must_use]
    pub(crate) fn pan_just_ended(self) -> bool {
        self.pan == PanPhase::JustEnded
    }
}

/// External context passed into [`step_camera`].
pub(super) struct CameraInput<'a> {
    pub index: &'a Index,
    pub bounds: Rect,
    pub disk: &'a Request,
    pub blocks: &'a [LodBlock],
    pub selected: Option<Key>,
    pub animate: bool,
    pub any_popup_open: bool,
    pub marquee_active: bool,
    pub minimap: MinimapPeek,
}

fn state_key(ui: &Ui) -> Id {
    ui.id().with("treemap-camera-state")
}

fn take_state(ui: &Ui) -> ViewportState {
    ui.ctx()
        .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<ViewportState>(state_key(ui))))
}

fn store_state(ui: &Ui, state: ViewportState) {
    ui.ctx().data_mut(|d| {
        d.insert_temp(Id::new(TREEMAP_ZOOMED_KEY), state.motion.is_zoomed());
        d.insert_temp(state_key(ui), state);
    });
}

/// Minimap-initiated camera action (click-fly, live scrub, scroll zoom, or reset).
#[derive(Clone, Copy)]
pub(super) enum MinimapCameraOp {
    FlyCenter(Pos2),
    ScrubCenter(Pos2),
    ZoomAnchored(f32, Pos2),
    Reset,
}

pub(super) fn apply_minimap_op(ui: &Ui, op: MinimapCameraOp, animate: bool) {
    let mut state = take_state(ui);
    state.direct_source = None;
    state.trackpad.rebounding = false;
    state.pan_drag = None;
    match op {
        MinimapCameraOp::FlyCenter(norm_center) => state.motion.fly_to_center(norm_center, animate),
        MinimapCameraOp::ScrubCenter(norm_center) => {
            let clamped = clamp_center(norm_center, state.motion.zoom().max(1.0));
            let cur = state.motion.center();
            state.motion.apply_direct_pan(clamped - cur, false);
        }
        MinimapCameraOp::ZoomAnchored(factor, screen_u) => {
            state.motion.zoom_by_anchored(factor, screen_u, animate);
        }
        MinimapCameraOp::Reset => state.motion.fly_reset(animate),
    }
    request_repaint_if_visible(ui.ctx());
    store_state(ui, state);
}

/// Compute the dynamic upper zoom bound: unbounded (`HARD_ZOOM_LIMIT`) while multiple blocks or
/// expandable folders remain visible, locking cleanly at the exact cover zoom once a single
/// indivisible leaf file fills 100% of the viewport window.
fn compute_dynamic_max_zoom(index: &Index, blocks: &[LodBlock], view: CameraView) -> f64 {
    let sx = f64::from(view.bounds.width());
    let sy = f64::from(view.bounds.height());
    if sx < 1.0 || sy < 1.0 {
        return HARD_ZOOM_LIMIT;
    }
    let vis = view.visible_canvas_rect64();
    let center_x = view.center_f64.0 * sx;
    let center_y = view.center_f64.1 * sy;
    let Some(hit) = crate::map::hit_lod(blocks, center_x, center_y) else {
        return HARD_ZOOM_LIMIT;
    };
    let b = hit.block;
    let indivisible = !b.expanded
        && !b.aggregate
        && (b.id.0 as usize) < index.slots()
        && index.live(b.id)
        && (!index.is_dir(b.id) || index.children(b.id).next().is_none());
    if !indivisible {
        return HARD_ZOOM_LIMIT;
    }
    let eps = (vis.width().max(vis.height()) * 1e-4).max(1e-9);
    let padded_block = Rect64 {
        min_x: hit.rect64.min_x - eps,
        min_y: hit.rect64.min_y - eps,
        max_x: hit.rect64.max_x + eps,
        max_y: hit.rect64.max_y + eps,
    };
    if !padded_block.contains_rect(vis) {
        return HARD_ZOOM_LIMIT;
    }
    let dx = (center_x - hit.rect64.min_x).min(hit.rect64.max_x - center_x);
    let dy = (center_y - hit.rect64.min_y).min(hit.rect64.max_y - center_y);
    if dx <= 0.0 || dy <= 0.0 {
        return view.zoom_f64.clamp(1.0, HARD_ZOOM_LIMIT);
    }
    let exact_cover = (0.5 * sx / dx).max(0.5 * sy / dy);
    exact_cover.clamp(1.0, HARD_ZOOM_LIMIT)
}

/// Step the Treemap zoom/pan camera from trackpad gestures, one-handed mouse input, marquee edge
/// auto-pan, and pure keyboard navigation commands.
pub(super) fn step_camera(ui: &Ui, input_ctx: &CameraInput<'_>) -> CameraStep {
    let ctx = ui.ctx();
    let look = theme::look(ctx);
    let animate = input_ctx.animate && look.motion.treemap.enabled && !look.reduce_motion;
    let now = ctx.input(|i| i.time);
    let dt = SoftClock::tick(ctx, ui.id().with("treemap-camera-clock")).unwrap_or(0.0);

    let mut state = take_state(ui);
    let root = RootId::from_disk(input_ctx.disk);
    let mut drill_handoff = None;
    if state.last_root.is_some_and(|prev| prev != root) {
        if !state.motion.is_identity() {
            drill_handoff = Some(CameraView::from_motion(input_ctx.bounds, &state.motion));
        }
        state.motion.snap_identity();
        state.motion.set_max_zoom(HARD_ZOOM_LIMIT);
        state.direct_source = None;
        state.trackpad = TrackpadMomentum::default();
        state.pan_drag = None;
        state.key_pan_hold = 0.0;
        state.key_pan_vel = Vec2::ZERO;
    }
    state.last_root = Some(root);

    let pre_view = CameraView::from_motion(input_ctx.bounds, &state.motion);
    let pre_max = compute_dynamic_max_zoom(input_ctx.index, input_ctx.blocks, pre_view);
    state.motion.set_max_zoom(pre_max);

    let cmds = take_camera_commands(ctx);
    apply_keyboard_commands(&mut state, &cmds, input_ctx, animate);

    if state.last_selected != input_ctx.selected {
        state.last_selected = input_ctx.selected;
        if state.motion.is_zoomed()
            && let Some(key) = input_ctx.selected
            && key.volume == input_ctx.disk.volume
        {
            follow_block_into_view(&mut state, key.entry, input_ctx, animate);
        }
    }

    let mut active_wheel_or_pinch = false;
    if !input_ctx.any_popup_open && !input_ctx.minimap.captured {
        active_wheel_or_pinch =
            input::handle_pinch_and_wheel(ctx, &mut state, input_ctx, now, animate);
    }

    let pan = input::handle_pointer_pan(ctx, &mut state, input_ctx, now, animate);
    if input_ctx.marquee_active && state.motion.is_zoomed() {
        input::apply_marquee_edge_pan(ctx, &mut state, input_ctx.bounds);
    }

    let mid_view = CameraView::from_motion(input_ctx.bounds, &state.motion);
    let mid_max = compute_dynamic_max_zoom(input_ctx.index, input_ctx.blocks, mid_view);
    state.motion.set_max_zoom(mid_max);
    settle_idle_direct_gesture(ctx, &mut state, now, animate);

    let stepped = if animate {
        state.motion.step(dt, look)
    } else {
        if state.motion.is_animating() {
            state.motion.settle_direct(PINCH_SNAP_TO_ONE, false);
        }
        false
    };
    if stepped {
        request_repaint_if_visible(ctx);
    }

    let view = CameraView::from_motion(input_ctx.bounds, &state.motion);
    let post_max = compute_dynamic_max_zoom(input_ctx.index, input_ctx.blocks, view);
    state.motion.set_max_zoom(post_max);

    let navigating = pan == PanPhase::Active
        || active_wheel_or_pinch
        || state.motion.is_animating()
        || state.direct_source.is_some();
    if pan == PanPhase::Active {
        ctx.set_cursor_icon(CursorIcon::Grabbing);
        layers::suppress_tooltips(ctx);
    } else if navigating {
        layers::suppress_tooltips(ctx);
    }
    let show_minimap = state.motion.zoom_f64() > 1.02
        || f64::from(state.motion.target_zoom()) > 1.02
        || input_ctx.minimap.captured;

    store_state(ui, state);
    CameraStep {
        view,
        drill_handoff,
        pan,
        navigating,
        show_minimap,
    }
}

fn apply_keyboard_commands(
    state: &mut ViewportState,
    cmds: &[CameraCommand],
    input_ctx: &CameraInput<'_>,
    animate: bool,
) {
    for &cmd in cmds {
        match cmd {
            CameraCommand::Frame(center, zoom) => {
                state.direct_source = None;
                state.trackpad = TrackpadMomentum::default();
                state.motion.set_max_zoom(HARD_ZOOM_LIMIT);
                state.motion.zoom_by_anchored(
                    zoom / state.motion.target_zoom(),
                    pos2(0.5, 0.5),
                    animate,
                );
                state.motion.fly_to_center(center, animate);
            }
            CameraCommand::ZoomStep(sign) => {
                let factor = if sign > 0. {
                    KEY_ZOOM_STEP
                } else {
                    1.0 / KEY_ZOOM_STEP
                };
                let anchor_u = selected_anchor_norm(state, input_ctx).unwrap_or(pos2(0.5, 0.5));
                state.direct_source = None;
                state.trackpad.rebounding = false;
                state.motion.zoom_by_anchored(factor, anchor_u, animate);
            }
            CameraCommand::Reset => {
                state.direct_source = None;
                state.trackpad.rebounding = false;
                state.key_pan_hold = 0.0;
                state.key_pan_vel = Vec2::ZERO;
                state.motion.fly_reset(animate);
            }
            CameraCommand::FollowBlock(entry) => {
                if state.motion.is_zoomed() {
                    follow_block_into_view(state, entry, input_ctx, animate);
                }
            }
            CameraCommand::KeyPan { dir, dt } => {
                if !state.motion.is_zoomed() || dir.length_sq() <= 0. {
                    continue;
                }
                let step_dt = dt.clamp(1.0 / 240.0, 1.0 / 20.0);
                state.key_pan_hold = (state.key_pan_hold + step_dt).min(KEY_PAN_RAMP_SECS);
                let ramp = state.key_pan_hold / KEY_PAN_RAMP_SECS;
                let view_speed =
                    KEY_PAN_BASE_SPEED + (KEY_PAN_MAX_SPEED - KEY_PAN_BASE_SPEED) * ramp;
                let z = state.motion.zoom().max(1.0);
                let vel = dir.normalized() * (view_speed / z);
                state.trackpad.rebounding = false;
                state.motion.apply_direct_pan(vel * step_dt, true);
                state.key_pan_vel = vel;
                state.direct_source = Some(DirectSource::KeyPan);
            }
            CameraCommand::KeyPanRelease => {
                if state.direct_source == Some(DirectSource::KeyPan) {
                    state.direct_source = None;
                    let vel = std::mem::take(&mut state.key_pan_vel);
                    state.key_pan_hold = 0.0;
                    state.motion.release_with_velocity(vel, animate);
                }
            }
        }
    }
}

fn selected_anchor_norm(state: &ViewportState, input_ctx: &CameraInput<'_>) -> Option<Pos2> {
    let key = input_ctx
        .selected
        .filter(|k| k.volume == input_ctx.disk.volume)?;
    let block = input_ctx
        .blocks
        .iter()
        .rev()
        .find(|lb| lb.block.id == key.entry && !(lb.block.aggregate && lb.block.expanded))?;
    let view = CameraView::from_motion(input_ctx.bounds, &state.motion);
    let screen = view.rect64_to_screen(block.rect64);
    input_ctx
        .bounds
        .contains(screen.center())
        .then(|| view.screen_to_norm(screen.center()))
}

fn follow_block_into_view(
    state: &mut ViewportState,
    entry: EntryId,
    input_ctx: &CameraInput<'_>,
    animate: bool,
) {
    let Some(block) = input_ctx
        .blocks
        .iter()
        .rev()
        .find(|lb| lb.block.id == entry && !(lb.block.aggregate && lb.block.expanded))
    else {
        return;
    };
    let sx = f64::from(input_ctx.bounds.width());
    let sy = f64::from(input_ctx.bounds.height());
    if sx < 1. || sy < 1. {
        return;
    }
    let cx = (f64::midpoint(block.rect64.min_x, block.rect64.max_x) / sx) as f32;
    let cy = (f64::midpoint(block.rect64.min_y, block.rect64.max_y) / sy) as f32;
    let center = pos2(cx, cy);
    let view = state.motion.view_rect();
    let safe = view.shrink2(view.size() * 0.14);
    if safe.is_positive() && safe.contains(center) {
        return;
    }
    state.direct_source = None;
    state.trackpad.rebounding = false;
    state.motion.fly_to_center(center, animate);
}

fn settle_idle_direct_gesture(ctx: &Context, state: &mut ViewportState, now: f64, animate: bool) {
    let delay = match state.direct_source {
        Some(DirectSource::Pinch) => PINCH_SETTLE_DELAY,
        Some(DirectSource::TrackpadPan) => TRACKPAD_SETTLE_DELAY,
        Some(DirectSource::KeyPan) | None => return,
    };
    let elapsed = now - state.last_direct_time;
    if elapsed >= delay {
        state.direct_source = None;
        state.trackpad.rebounding = false;
        state.motion.settle_direct(PINCH_SNAP_TO_ONE, animate);
        request_repaint_if_visible(ctx);
    } else {
        let wait = (delay - elapsed).clamp(0.008, 0.05);
        request_repaint_after_if_visible(ctx, Duration::from_secs_f64(wait));
    }
}
