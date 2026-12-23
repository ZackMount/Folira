use super::{SoftScalar, Spring, spring::oscillate};
use crate::tokens::Look;
use egui::{Pos2, Rect, Vec2, pos2, vec2};
mod frame;
use frame::Framing;

/// Exponential friction rate (s^-1) for inertial panning after mouse drag, trackpad momentum
/// handoff, or keyboard pan release. Tuned near macOS scroll deceleration for fluid, long glides.
const COAST_FRICTION: f64 = 2.35;
/// Minimum coast speed (viewport widths / sec) before snapping cleanly to rest.
const COAST_STOP_VIEW_SPEED: f64 = 0.0018;
/// Elastic rubber-band overscroll headroom as a fraction of the active viewport span.
const PAN_OVERSCROLL_FRAC: f64 = 0.36;
/// Maximum rubber-band over-zoom in log-space beyond `[min_zoom, max_zoom]`.
const ZOOM_OVER_LOG: f64 = 0.26;
/// Snap-to-rest tolerances for zoom and center springs (in viewport-relative units).
const ZOOM_EPS: f64 = 0.0006;
const CENTER_EPS: f64 = 0.0002;

/// High-precision (`f64`) velocity-carrying scalar for deep zoom camera coordinates (`<= 512x`)
/// where `f32` ULP near `1.0` would otherwise cause visible sub-pixel stepping.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Scalar64 {
    value: f64,
    velocity: f64,
}

impl Scalar64 {
    const fn at(value: f64) -> Self {
        Self {
            value,
            velocity: 0.0,
        }
    }

    fn step_with(&mut self, target: f64, dt: f64, spring: Spring, eps: f64, l: Look) -> bool {
        let disp = self.value - target;
        if disp == 0.0 && self.velocity == 0.0 {
            return true;
        }
        let (omega, zeta) = spring.params_for(l);
        let (omega, zeta) = (f64::from(omega), f64::from(zeta));
        if dt > 0.0 {
            let (new_disp, vel) = oscillate(disp, self.velocity, dt, omega, zeta);
            self.value = target + new_disp;
            self.velocity = vel;
        }
        let settled = (self.value - target).abs() <= eps && self.velocity.abs() <= eps * omega;
        if settled {
            *self = Self::at(target);
        }
        settled
    }
}

fn rubber_band_f64(delta: f64, limit: f64) -> f64 {
    if limit <= 0.0 || delta == 0.0 {
        return 0.0;
    }
    let abs = delta.abs();
    delta.signum() * (abs * limit) / (abs + limit)
}

fn unrubber_band_f64(offset: f64, limit: f64) -> f64 {
    if limit <= 0.0 || offset == 0.0 {
        return 0.0;
    }
    let abs = offset.abs().min(limit * 0.96);
    offset.signum() * (abs * limit) / (limit - abs)
}

fn clamp_center_f64(cx: f64, cy: f64, zoom: f64) -> (f64, f64) {
    let half = (0.5 / zoom.max(1.0)).min(0.5);
    (cx.clamp(half, 1.0 - half), cy.clamp(half, 1.0 - half))
}

fn rubber_band_center_f64(cx: f64, cy: f64, zoom: f64) -> (f64, f64) {
    let z = zoom.max(1.0);
    let half = (0.5 / z).min(0.5);
    let limit = PAN_OVERSCROLL_FRAC / z;
    let map_axis = |v: f64| {
        if v < half {
            half - rubber_band_f64(half - v, limit)
        } else if v > 1.0 - half {
            (1.0 - half) + rubber_band_f64(v - (1.0 - half), limit)
        } else {
            v
        }
    };
    (map_axis(cx), map_axis(cy))
}

fn rubber_band_log_zoom_f64(raw_log: f64, max_log: f64) -> f64 {
    if raw_log < 0.0 {
        -rubber_band_f64(-raw_log, ZOOM_OVER_LOG)
    } else if raw_log > max_log {
        max_log + rubber_band_f64(raw_log - max_log, ZOOM_OVER_LOG)
    } else {
        raw_log
    }
}

/// Smooth `C^1` rubber-band displacement: slope `1.0` at `delta == 0`, asymptotically bounded by
/// `limit`. Used when panning or pinching past legal viewport bounds.
#[must_use]
pub fn rubber_band(delta: f32, limit: f32) -> f32 {
    rubber_band_f64(f64::from(delta), f64::from(limit)) as f32
}

/// Inverse of [`rubber_band`] for accumulating continuous gestures inside the rubber-band zone
/// without velocity discontinuities.
#[must_use]
pub fn unrubber_band(offset: f32, limit: f32) -> f32 {
    unrubber_band_f64(f64::from(offset), f64::from(limit)) as f32
}

/// Legal normalized center range `[half ..= 1.0 - half]` for a given `zoom >= 1.0`.
#[must_use]
pub fn clamp_center(center: Pos2, zoom: f32) -> Pos2 {
    let (x, y) = clamp_center_f64(f64::from(center.x), f64::from(center.y), f64::from(zoom));
    pos2(x as f32, y as f32)
}

/// Apply smooth rubber-band resistance to a raw normalized center outside legal bounds.
#[must_use]
pub fn rubber_band_center(raw: Pos2, zoom: f32) -> Pos2 {
    let (x, y) = rubber_band_center_f64(f64::from(raw.x), f64::from(raw.y), f64::from(zoom));
    pos2(x as f32, y as f32)
}

/// Apply smooth rubber-band resistance to raw `log_zoom` outside `[0.0 ..= max_log]`.
#[must_use]
pub fn rubber_band_log_zoom(raw_log: f32, max_log: f32) -> f32 {
    rubber_band_log_zoom_f64(f64::from(raw_log), f64::from(max_log)) as f32
}

/// Target state for a velocity-preserving spring camera flight.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FlightTarget {
    cx: f64,
    cy: f64,
    log_zoom: f64,
    center_spring: Spring,
    anchor: Option<((f64, f64), (f64, f64))>,
}

/// Active motion regime for [`ViewportMotion`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum CameraMode {
    #[default]
    Idle,
    /// Finger/mouse actively steering the camera; elastic overscroll allowed until release.
    Direct,
    /// Post-drag momentum coasting with independent per-axis friction and symmetric elastic
    /// boundary springs (`Spring::Boundary`), plus optional zoom settle if over-zoomed.
    Coast {
        target_log_zoom: f64,
    },
    /// Velocity-preserving spring flight toward a target `(center, log_zoom)`, optionally pinning
    /// a fixed `canvas_anchor` beneath normalized `screen_anchor` throughout the zoom curve.
    Flight(FlightTarget),
    Frame(Framing),
}

/// Pure-math 2D zoom/pan camera physics in normalized `[0..1]^2` canvas space.
///
/// Combines direct manipulation with soft elastic edge resistance, independent per-axis inertial
/// coasting with symmetric boundary spring bounce-back, and anchored log-zoom spring flights.
#[derive(Clone, Copy, Debug)]
pub struct ViewportMotion {
    cx: Scalar64,
    cy: Scalar64,
    log_zoom: Scalar64,
    min_log_zoom: f64,
    max_log_zoom: f64,
    mode: CameraMode,
}

impl Default for ViewportMotion {
    fn default() -> Self {
        Self::new(1e9)
    }
}

impl ViewportMotion {
    #[must_use]
    pub fn new(max_zoom: f64) -> Self {
        Self {
            cx: Scalar64::at(0.5),
            cy: Scalar64::at(0.5),
            log_zoom: Scalar64::at(0.0),
            min_log_zoom: 0.0,
            max_log_zoom: max_zoom.max(1.0).ln(),
            mode: CameraMode::Idle,
        }
    }

    /// Update the dynamic upper zoom bound (e.g. once a single indivisible leaf file fills the
    /// entire viewport). Clamps any in-flight zoom target so wheel/keyboard flights land smoothly.
    pub fn set_max_zoom(&mut self, max_zoom: f64) {
        let max_log = max_zoom.max(1.0).ln();
        self.max_log_zoom = max_log;
        match &mut self.mode {
            CameraMode::Flight(target) if target.log_zoom > max_log => {
                target.log_zoom = max_log;
            }
            CameraMode::Coast { target_log_zoom } if *target_log_zoom > max_log => {
                *target_log_zoom = max_log;
            }
            _ => {}
        }
    }

    #[must_use]
    pub fn max_zoom_f64(&self) -> f64 {
        self.max_log_zoom.exp()
    }

    #[must_use]
    pub fn zoom(&self) -> f32 {
        self.zoom_f64() as f32
    }

    #[must_use]
    pub fn zoom_f64(&self) -> f64 {
        self.log_zoom.value.exp()
    }

    #[must_use]
    pub fn target_zoom(&self) -> f32 {
        match self.mode {
            CameraMode::Flight(target) => target.log_zoom.exp() as f32,
            CameraMode::Frame(target) => target.log_zoom.exp() as f32,
            CameraMode::Coast { target_log_zoom } => target_log_zoom.exp() as f32,
            _ => self.zoom(),
        }
    }

    #[must_use]
    pub fn center(&self) -> Pos2 {
        pos2(self.cx.value as f32, self.cy.value as f32)
    }

    #[must_use]
    pub fn center_f64(&self) -> (f64, f64) {
        (self.cx.value, self.cy.value)
    }

    #[must_use]
    pub fn velocity(&self) -> Vec2 {
        vec2(self.cx.velocity as f32, self.cy.velocity as f32)
    }

    /// Current signed overscroll past legal center bounds in normalized canvas coordinates
    /// (negative when past left/top edge, positive when past right/bottom edge, `0` inside).
    #[must_use]
    pub fn overscroll(&self) -> Vec2 {
        let z = self.zoom_f64().max(1.0);
        let half = (0.5 / z).min(0.5);
        let axis = |v: f64| {
            if v < half {
                v - half
            } else if v > 1.0 - half {
                v - (1.0 - half)
            } else {
                0.0
            }
        };
        vec2(axis(self.cx.value) as f32, axis(self.cy.value) as f32)
    }

    #[must_use]
    pub fn is_identity(&self) -> bool {
        self.log_zoom.value.abs() < 1e-4
            && (self.cx.value - 0.5).abs() < 1e-4
            && (self.cy.value - 0.5).abs() < 1e-4
            && !self.is_animating()
    }

    #[must_use]
    pub fn is_zoomed(&self) -> bool {
        self.zoom() > 1.015 || self.target_zoom() > 1.015
    }

    #[must_use]
    pub fn is_animating(&self) -> bool {
        matches!(
            self.mode,
            CameraMode::Coast { .. } | CameraMode::Flight { .. } | CameraMode::Frame(_)
        )
    }

    #[must_use]
    pub fn is_coasting(&self) -> bool {
        matches!(self.mode, CameraMode::Coast { .. })
    }

    /// Current visible window in normalized `[0..1]^2` canvas space.
    #[must_use]
    pub fn view_rect(&self) -> Rect {
        let z = self.zoom_f64().max(0.5);
        let half = 0.5 / z;
        Rect::from_min_max(
            pos2((self.cx.value - half) as f32, (self.cy.value - half) as f32),
            pos2((self.cx.value + half) as f32, (self.cy.value + half) as f32),
        )
    }

    /// Convert a normalized screen position `u` in `[0..1]^2` to normalized canvas space.
    #[must_use]
    pub fn screen_norm_to_canvas_norm(&self, u: Pos2) -> Pos2 {
        let (x, y) = self.screen_norm_to_canvas_f64((f64::from(u.x), f64::from(u.y)));
        pos2(x as f32, y as f32)
    }

    fn screen_norm_to_canvas_f64(&self, u: (f64, f64)) -> (f64, f64) {
        let inv = 1.0 / self.zoom_f64().max(0.5);
        (
            self.cx.value + (u.0 - 0.5) * inv,
            self.cy.value + (u.1 - 0.5) * inv,
        )
    }

    /// Snap immediately to the unzoomed `1.0x` rest state (zero animation).
    pub fn snap_identity(&mut self) {
        self.cx = Scalar64::at(0.5);
        self.cy = Scalar64::at(0.5);
        self.log_zoom = Scalar64::at(0.0);
        self.mode = CameraMode::Idle;
    }

    /// Apply a live direct pinch zoom factor around normalized screen anchor `u` in `[0..1]^2`,
    /// preserving exact pixel anchoring with smooth rubber-band past `[1.0, max_zoom]`.
    pub fn apply_direct_pinch(&mut self, factor: f32, screen_u: Pos2) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let su = (f64::from(screen_u.x), f64::from(screen_u.y));
        let anchor = self.screen_norm_to_canvas_f64(su);
        let raw_prev = if self.log_zoom.value < self.min_log_zoom {
            self.min_log_zoom
                - unrubber_band_f64(self.min_log_zoom - self.log_zoom.value, ZOOM_OVER_LOG)
        } else if self.log_zoom.value > self.max_log_zoom {
            self.max_log_zoom
                + unrubber_band_f64(self.log_zoom.value - self.max_log_zoom, ZOOM_OVER_LOG)
        } else {
            self.log_zoom.value
        };
        let next_log =
            rubber_band_log_zoom_f64(raw_prev + f64::from(factor).ln(), self.max_log_zoom);
        let next_zoom = next_log.exp();
        let next_raw_x = anchor.0 - (su.0 - 0.5) / next_zoom;
        let next_raw_y = anchor.1 - (su.1 - 0.5) / next_zoom;
        let (bx, by) = if next_zoom <= 1.0 {
            (0.5, 0.5)
        } else {
            rubber_band_center_f64(next_raw_x, next_raw_y, next_zoom)
        };
        self.log_zoom = Scalar64::at(next_log);
        self.cx = Scalar64::at(bx);
        self.cy = Scalar64::at(by);
        self.mode = CameraMode::Direct;
    }

    /// Apply a live direct pan delta in normalized canvas units (already divided by `zoom`).
    /// When `allow_rubber_band` is true, dragging past edges resists softly instead of hard-clamping.
    pub fn apply_direct_pan(&mut self, canvas_delta: Vec2, allow_rubber_band: bool) {
        let z = self.zoom_f64().max(1.0);
        let half = (0.5 / z).min(0.5);
        let limit = PAN_OVERSCROLL_FRAC / z;
        let apply_axis = |cur: f64, d: f64| {
            if !allow_rubber_band {
                return (cur + d).clamp(half, 1.0 - half);
            }
            let raw = if cur < half {
                half - unrubber_band_f64(half - cur, limit)
            } else if cur > 1.0 - half {
                (1.0 - half) + unrubber_band_f64(cur - (1.0 - half), limit)
            } else {
                cur
            };
            let next = raw + d;
            if next < half {
                half - rubber_band_f64(half - next, limit)
            } else if next > 1.0 - half {
                (1.0 - half) + rubber_band_f64(next - (1.0 - half), limit)
            } else {
                next
            }
        };
        self.cx = Scalar64::at(apply_axis(self.cx.value, f64::from(canvas_delta.x)));
        self.cy = Scalar64::at(apply_axis(self.cy.value, f64::from(canvas_delta.y)));
        self.mode = CameraMode::Direct;
    }

    /// Settle after a direct gesture (pinch or trackpad scroll) finishes: snap tiny zooms (`< 1.04x`)
    /// cleanly back to `1.0x`, and rebound any rubber-band over-zoom or overscroll with
    /// [`Spring::Boundary`] so returning speed matches the outgoing elastic curve.
    pub fn settle_direct(&mut self, snap_to_one_threshold: f32, animate: bool) {
        if !animate && let CameraMode::Frame(target) = self.mode {
            self.land_frame(target);
            return;
        }
        let raw_z = self.zoom_f64();
        let target_log = if raw_z < f64::from(snap_to_one_threshold) {
            0.0
        } else {
            self.log_zoom
                .value
                .clamp(self.min_log_zoom, self.max_log_zoom)
        };
        let target_zoom = target_log.exp();
        let (tcx, tcy) = clamp_center_f64(self.cx.value, self.cy.value, target_zoom);
        let zoom_changed = (target_log - self.log_zoom.value).abs() > ZOOM_EPS;
        let center_eps = CENTER_EPS / target_zoom.max(1.0);
        let center_changed = (tcx - self.cx.value).hypot(tcy - self.cy.value) > center_eps;
        if !zoom_changed && !center_changed {
            self.log_zoom = Scalar64::at(target_log);
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.mode = CameraMode::Idle;
            return;
        }
        if !animate {
            self.log_zoom = Scalar64::at(target_log);
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.mode = CameraMode::Idle;
            return;
        }
        if zoom_changed {
            self.mode = CameraMode::Flight(FlightTarget {
                cx: tcx,
                cy: tcy,
                log_zoom: target_log,
                center_spring: Spring::Boundary,
                anchor: None,
            });
        } else {
            self.cx.velocity = 0.0;
            self.cy.velocity = 0.0;
            self.mode = CameraMode::Coast {
                target_log_zoom: target_log,
            };
        }
    }

    /// Release a drag pan (or trackpad edge momentum handoff) into independent per-axis inertial
    /// coasting with `canvas_velocity` (normalized/sec). Both in-bounds glides and elastic edge
    /// rebounds run continuously through [`CameraMode::Coast`] without braking stalls.
    pub fn release_with_velocity(&mut self, canvas_velocity: Vec2, animate: bool) {
        let clamped_log = self
            .log_zoom
            .value
            .clamp(self.min_log_zoom, self.max_log_zoom);
        let target_zoom = clamped_log.exp();
        let (tcx, tcy) = clamp_center_f64(self.cx.value, self.cy.value, target_zoom);
        if !animate {
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.log_zoom = Scalar64::at(clamped_log);
            self.mode = CameraMode::Idle;
            return;
        }
        let z = self.zoom_f64().max(1.0);
        let min_speed = COAST_STOP_VIEW_SPEED / z;
        let center_eps = CENTER_EPS / z;
        let overscrolled = (tcx - self.cx.value).hypot(tcy - self.cy.value) > center_eps
            || (clamped_log - self.log_zoom.value).abs() > ZOOM_EPS;
        let vx = f64::from(canvas_velocity.x);
        let vy = f64::from(canvas_velocity.y);
        if !overscrolled && vx.hypot(vy) < min_speed {
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.log_zoom = Scalar64::at(clamped_log);
            self.mode = CameraMode::Idle;
            return;
        }
        self.cx.velocity = vx;
        self.cy.velocity = vy;
        self.mode = CameraMode::Coast {
            target_log_zoom: clamped_log,
        };
    }

    /// Smoothly fly to a new zoom multiplied by `factor`, pinning the canvas point under `screen_u`.
    /// Consecutive wheel ticks accumulate seamlessly onto the in-flight target while preserving velocity.
    pub fn zoom_by_anchored(&mut self, factor: f32, screen_u: Pos2, animate: bool) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let su = (f64::from(screen_u.x), f64::from(screen_u.y));
        let live_canvas = self.screen_norm_to_canvas_f64(su);
        let (base_log, anchor_canvas) = match self.mode {
            CameraMode::Flight(FlightTarget {
                log_zoom,
                anchor: Some((prev_u, prev_canvas)),
                ..
            }) if (prev_u.0 - su.0).hypot(prev_u.1 - su.1) < 0.015
                && (prev_canvas.0 - live_canvas.0).hypot(prev_canvas.1 - live_canvas.1)
                    < 1e-3 / self.zoom_f64().max(1.0) =>
            {
                (log_zoom, prev_canvas)
            }
            _ => (
                self.log_zoom
                    .value
                    .clamp(self.min_log_zoom, self.max_log_zoom),
                live_canvas,
            ),
        };
        let raw_target = base_log + f64::from(factor).ln();
        let target_log = if raw_target < 1.03_f64.ln() && factor < 1.0 {
            0.0
        } else {
            raw_target.clamp(self.min_log_zoom, self.max_log_zoom)
        };
        if (target_log - self.log_zoom.value).abs() < ZOOM_EPS && self.is_identity() {
            return;
        }
        let target_zoom = target_log.exp();
        let (tcx, tcy) = if target_log <= 1e-4 {
            (0.5, 0.5)
        } else {
            clamp_center_f64(
                anchor_canvas.0 - (su.0 - 0.5) / target_zoom,
                anchor_canvas.1 - (su.1 - 0.5) / target_zoom,
                target_zoom,
            )
        };
        if !animate {
            self.log_zoom = Scalar64::at(target_log);
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.mode = CameraMode::Idle;
            return;
        }
        let anchor = (target_log > 1e-4).then_some((su, anchor_canvas));
        self.mode = CameraMode::Flight(FlightTarget {
            cx: tcx,
            cy: tcy,
            log_zoom: target_log,
            center_spring: Spring::Scroll,
            anchor,
        });
    }

    /// Smoothly fly the camera center to `target_center` (clamped) while keeping the current target zoom.
    pub fn fly_to_center(&mut self, target_center: Pos2, animate: bool) {
        let target_log = match self.mode {
            CameraMode::Flight(target) => target.log_zoom,
            CameraMode::Frame(target) => target.log_zoom,
            CameraMode::Coast { target_log_zoom } => target_log_zoom,
            _ => self
                .log_zoom
                .value
                .clamp(self.min_log_zoom, self.max_log_zoom),
        };
        let (tcx, tcy) = clamp_center_f64(
            f64::from(target_center.x),
            f64::from(target_center.y),
            target_log.exp(),
        );
        if !animate {
            self.log_zoom = Scalar64::at(target_log);
            self.cx = Scalar64::at(tcx);
            self.cy = Scalar64::at(tcy);
            self.mode = CameraMode::Idle;
            return;
        }
        self.mode = CameraMode::Flight(FlightTarget {
            cx: tcx,
            cy: tcy,
            log_zoom: target_log,
            center_spring: Spring::Smooth,
            anchor: None,
        });
    }

    /// Smoothly fly back to the unzoomed `1.0x` overview.
    pub fn fly_reset(&mut self, animate: bool) {
        if !animate {
            self.snap_identity();
            return;
        }
        self.mode = CameraMode::Flight(FlightTarget {
            cx: 0.5,
            cy: 0.5,
            log_zoom: 0.0,
            center_spring: Spring::Smooth,
            anchor: None,
        });
    }

    /// Advance physics by `dt` scaled seconds. Returns `true` while still animating (needs repaint).
    pub fn step(&mut self, dt: f32, look: Look) -> bool {
        let dt = f64::from(dt.max(0.0));
        match self.mode {
            CameraMode::Idle | CameraMode::Direct => false,
            CameraMode::Coast { target_log_zoom } => self.step_coast(dt, look, target_log_zoom),
            CameraMode::Flight(target) => self.step_flight(dt, look, target),
            CameraMode::Frame(target) => self.step_frame(dt, look, target),
        }
    }

    fn step_coast(&mut self, dt: f64, look: Look, target_log_zoom: f64) -> bool {
        let z_done = self
            .log_zoom
            .step_with(target_log_zoom, dt, Spring::Boundary, ZOOM_EPS, look);
        let z = self.zoom_f64().max(1.0);
        let half = (0.5 / z).min(0.5);
        let lo = half;
        let hi = 1.0 - half;
        let x_done = step_coast_axis(&mut self.cx, lo, hi, z, dt, look);
        let y_done = step_coast_axis(&mut self.cy, lo, hi, z, dt, look);
        if z_done && x_done && y_done {
            self.log_zoom = Scalar64::at(target_log_zoom);
            let (cx, cy) = clamp_center_f64(self.cx.value, self.cy.value, target_log_zoom.exp());
            self.cx = Scalar64::at(cx);
            self.cy = Scalar64::at(cy);
            self.mode = CameraMode::Idle;
            false
        } else {
            true
        }
    }

    fn step_flight(&mut self, dt: f64, look: Look, target: FlightTarget) -> bool {
        let z_done = self
            .log_zoom
            .step_with(target.log_zoom, dt, Spring::Layout, ZOOM_EPS, look);
        let cur_zoom = self.zoom_f64().max(1.0);
        let (goal_x, goal_y, c_done) = if let Some((su, ca)) = target.anchor {
            let (ix, iy) = clamp_center_f64(
                ca.0 - (su.0 - 0.5) / cur_zoom,
                ca.1 - (su.1 - 0.5) / cur_zoom,
                cur_zoom,
            );
            let prev_x = self.cx.value;
            let prev_y = self.cy.value;
            self.cx.value = ix;
            self.cy.value = iy;
            if dt > 1e-4 {
                self.cx.velocity = (ix - prev_x) / dt;
                self.cy.velocity = (iy - prev_y) / dt;
            }
            (ix, iy, z_done)
        } else {
            let eps = CENTER_EPS / cur_zoom;
            let xd = self
                .cx
                .step_with(target.cx, dt, target.center_spring, eps, look);
            let yd = self
                .cy
                .step_with(target.cy, dt, target.center_spring, eps, look);
            (target.cx, target.cy, xd && yd)
        };
        if z_done && c_done {
            self.log_zoom = Scalar64::at(target.log_zoom);
            self.cx = Scalar64::at(goal_x);
            self.cy = Scalar64::at(goal_y);
            self.mode = CameraMode::Idle;
            false
        } else {
            true
        }
    }
}

/// Advance a single camera axis through free exponential coasting inside `[lo, hi]` and symmetric
/// critically-damped elastic bounce (`Spring::Boundary`) outside `[lo, hi]`.
fn step_coast_axis(axis: &mut Scalar64, lo: f64, hi: f64, zoom: f64, dt: f64, look: Look) -> bool {
    let min_speed = COAST_STOP_VIEW_SPEED / zoom;
    let eps = CENTER_EPS / zoom;
    let (omega, _) = Spring::Boundary.params_for(look);
    // Cap only extreme entry velocity so peak bounce `v / (e * omega)` stays inside overscroll cap.
    let max_wall_v = std::f64::consts::E * f64::from(omega) * (PAN_OVERSCROLL_FRAC / zoom);

    if axis.value < lo || axis.value > hi {
        let edge = if axis.value < lo { lo } else { hi };
        let outward = if axis.value < lo {
            axis.velocity < 0.0
        } else {
            axis.velocity > 0.0
        };
        if outward {
            axis.velocity = axis.velocity.clamp(-max_wall_v, max_wall_v);
        }
        let settled = axis.step_with(edge, dt, Spring::Boundary, eps, look);
        // If the user flicked inward from overscroll and crossed back into the interior, hand off
        // cleanly into free coasting instead of pulling them back toward the wall.
        if !settled && axis.value > lo && axis.value < hi {
            return axis.velocity.abs() <= min_speed;
        }
        return settled;
    }

    if axis.velocity.abs() <= min_speed {
        axis.velocity = 0.0;
        return true;
    }

    if dt > 0.0 {
        let decay = (-COAST_FRICTION * dt).exp();
        let travel = axis.velocity * (1.0 - decay) / COAST_FRICTION;
        let next_pos = axis.value + travel;
        let next_speed = axis.velocity * decay;

        if next_pos < lo || next_pos > hi {
            let edge = if next_pos < lo { lo } else { hi };
            // Solve exact boundary crossing time `t_hit` so wall impact has zero velocity jump.
            let gap = edge - axis.value;
            let ratio = (1.0 - gap * COAST_FRICTION / axis.velocity).clamp(1e-6, 1.0);
            let t_hit = (-ratio.ln() / COAST_FRICTION).clamp(0.0, dt);
            let v_hit =
                (axis.velocity * (-COAST_FRICTION * t_hit).exp()).clamp(-max_wall_v, max_wall_v);
            axis.value = edge;
            axis.velocity = v_hit;
            let rem = (dt - t_hit).max(0.0);
            return axis.step_with(edge, rem, Spring::Boundary, eps, look);
        }

        axis.value = next_pos;
        axis.velocity = next_speed;
    }

    if axis.velocity.abs() <= min_speed {
        axis.velocity = 0.0;
        true
    } else {
        false
    }
}

/// Velocity-preserving 2D spring position used for smooth floating HUD glides.
#[derive(Clone, Copy, Debug, Default)]
pub struct Glide2D {
    x: SoftScalar,
    y: SoftScalar,
    initialized: bool,
}

impl Glide2D {
    #[must_use]
    pub fn pos(&self) -> Pos2 {
        pos2(self.x.value, self.y.value)
    }

    #[must_use]
    pub fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub fn snap(&mut self, p: Pos2) {
        self.x = SoftScalar::at(p.x);
        self.y = SoftScalar::at(p.y);
        self.initialized = true;
    }

    pub fn set_with_velocity(&mut self, p: Pos2, vel: Vec2) {
        self.x = SoftScalar {
            value: p.x,
            velocity: vel.x,
        };
        self.y = SoftScalar {
            value: p.y,
            velocity: vel.y,
        };
        self.initialized = true;
    }

    /// Advance toward `target` by `dt` scaled seconds. Returns `true` while still moving.
    pub fn step(&mut self, target: Pos2, dt: f32, spring: Spring, look: Look) -> bool {
        if !self.initialized {
            self.snap(target);
            return false;
        }
        let xd = self.x.step_with(target.x, dt, spring, 0.2, look);
        let yd = self.y.step_with(target.y, dt, spring, 0.2, look);
        !(xd && yd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anchored_pinch_and_wheel_keep_cursor_point_pinned() {
        let look = Look::default();
        let mut cam = ViewportMotion::new(1e9);
        let cursor = pos2(0.72, 0.31);
        let before = cam.screen_norm_to_canvas_norm(cursor);

        cam.apply_direct_pinch(2.5, cursor);
        let after_pinch = cam.screen_norm_to_canvas_norm(cursor);
        assert!(
            (after_pinch - before).length() < 1e-4,
            "direct pinch drifted anchor: before={before:?}, after={after_pinch:?}"
        );

        let before_wheel = cam.screen_norm_to_canvas_norm(cursor);
        cam.zoom_by_anchored(1.6, cursor, true);
        for _ in 0..40 {
            let _ = cam.step(1.0 / 60.0, look);
            let mid = cam.screen_norm_to_canvas_norm(cursor);
            assert!(
                (mid - before_wheel).length() < 2e-3,
                "wheel flight drifted cursor anchor: before={before_wheel:?}, mid={mid:?}"
            );
        }
    }

    #[test]
    fn inertia_coasts_long_and_bounces_symmetrically_per_axis() {
        let look = Look::default();
        let mut cam = ViewportMotion::new(1e9);
        cam.zoom_by_anchored(4.0, pos2(0.5, 0.5), false);
        let start_x = cam.center().x;

        // Moderate fling inside bounds glides a substantial distance with low friction (~v0/2.35).
        cam.release_with_velocity(vec2(0.35, 0.0), true);
        assert!(cam.is_coasting());
        let mut steps = 0;
        while cam.step(1.0 / 60.0, look) && steps < 240 {
            steps += 1;
        }
        assert!(!cam.is_animating(), "coast should settle within 4s");
        assert!(
            cam.center().x > start_x + 0.12,
            "strong inertia should carry farther than 0.12, got {}",
            cam.center().x - start_x
        );

        // Diagonal fling: X hits right wall (0.875) while Y keeps gliding independently.
        cam.fly_to_center(pos2(0.84, 0.40), false);
        cam.release_with_velocity(vec2(1.4, 0.45), true);
        let mut peak_x = 0.84_f32;
        let mut y_after_x_hit = 0.40_f32;
        for step in 0..240 {
            let alive = cam.step(1.0 / 60.0, look);
            peak_x = peak_x.max(cam.center().x);
            if step == 40 {
                y_after_x_hit = cam.center().y;
            }
            if !alive {
                break;
            }
        }
        assert!(!cam.is_animating(), "wall bounce must settle cleanly");
        assert!(
            peak_x > 0.895,
            "wall impact should carry noticeable symmetric overshoot past 0.875, peak={peak_x}"
        );
        assert!(
            (cam.center().x - 0.875).abs() < 1e-3,
            "expected legal right bound 0.875, got {}",
            cam.center().x
        );
        assert!(
            y_after_x_hit > 0.48 && cam.center().y > 0.54,
            "Y axis must keep coasting smoothly while X bounces on the wall: mid={y_after_x_hit}, final={}",
            cam.center().y
        );
    }

    #[test]
    fn rubber_band_over_pinch_and_tiny_zoom_settle_back_to_legal_range() {
        let look = Look::default();
        let mut cam = ViewportMotion::new(1e9);
        cam.apply_direct_pinch(0.75, pos2(0.5, 0.5));
        assert!(cam.zoom() < 1.0 && cam.zoom() > 0.78);
        cam.settle_direct(1.04, true);
        for _ in 0..150 {
            if !cam.step(1.0 / 60.0, look) {
                break;
            }
        }
        assert!(
            cam.is_identity(),
            "over-pinch below 1x must snap back to 1.0x"
        );
    }
}
