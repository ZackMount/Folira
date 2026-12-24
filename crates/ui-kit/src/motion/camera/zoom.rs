use super::{
    CENTER_EPS, CameraMode, FlightTarget, Look, Scalar64, Spring, ViewportMotion, ZOOM_EPS,
    ZOOM_OVER_LOG, clamp_center_f64, rubber_band_log_zoom_f64, unrubber_band_f64,
};
use egui::Pos2;

impl ViewportMotion {
    /// Follow the pinch anchor until the canvas edges constrain it. Only the scale
    /// stretches past the zoom limits.
    pub fn apply_direct_pinch(&mut self, factor: f32, screen_u: Pos2) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        // A leaf can lower the zoom limit under a moving camera. Zooming out
        // starts from the displayed scale, not an inferred overshoot at that new limit.
        let limit = if factor < 1. {
            self.max_log_zoom.max(self.log_zoom.value)
        } else {
            self.max_log_zoom
        };
        let raw_prev = if self.log_zoom.value < self.min_log_zoom {
            self.min_log_zoom
                - unrubber_band_f64(self.min_log_zoom - self.log_zoom.value, ZOOM_OVER_LOG)
        } else if self.log_zoom.value > limit {
            limit + unrubber_band_f64(self.log_zoom.value - limit, ZOOM_OVER_LOG)
        } else {
            self.log_zoom.value
        };
        let resisted = rubber_band_log_zoom_f64(raw_prev + f64::from(factor).ln(), limit);
        // A newly lowered limit can be farther away than the entire elastic range.
        // Let release handle that excess rather than reversing the user's gesture.
        let next_log = if factor < 1. {
            resisted.min(self.log_zoom.value)
        } else {
            resisted.max(self.log_zoom.value)
        };
        let old_zoom = self.zoom_f64().max(1.);
        let zoom = next_log.exp().max(1.);
        let old_half = 0.5 / old_zoom;
        let half = 0.5 / zoom;
        // Let the visible gap to each edge close quadratically with the remaining
        // screen travel. A hard clamp stops one axis abruptly halfway through a pinch.
        let retain = if zoom < old_zoom {
            ((zoom - 1.) / (old_zoom - 1.)).powi(2) * old_zoom / zoom
        } else {
            0.
        };
        // Negative gaps are overhangs inherited from a drag, not new pinch travel.
        let overhang = (old_zoom / zoom).min(1.);
        let gap = |distance: f64| distance * if distance < 0. { overhang } else { retain };
        let axis = |center: f64, u: f32| {
            let anchored = center + (2. * f64::from(u) - 1.) * (old_half - half);
            let lo = half + gap(center - old_half);
            let hi = 1. - half - gap(1. - old_half - center);
            anchored.clamp(lo, hi)
        };
        self.log_zoom = Scalar64::at(next_log);
        self.cx = Scalar64::at(axis(self.cx.value, screen_u.x));
        self.cy = Scalar64::at(axis(self.cy.value, screen_u.y));
        self.mode = CameraMode::Direct;
    }

    /// Return small pinches to the overview and rebound at the remaining pan or zoom limits.
    pub fn settle_direct(&mut self, snap_to_one_threshold: f32, animate: bool) {
        if !animate && let CameraMode::Frame(target) = self.mode {
            self.land_frame(target);
            return;
        }
        let raw_z = self.zoom_f64();
        if raw_z < f64::from(snap_to_one_threshold) {
            self.fly_reset(animate);
            return;
        }
        let target_log = self
            .log_zoom
            .value
            .clamp(self.min_log_zoom, self.max_log_zoom);
        let target_zoom = target_log.exp();
        let (tcx, tcy) = clamp_center_f64(self.cx.value, self.cy.value, target_zoom);
        let zoom_changed = (target_log - self.log_zoom.value).abs() > ZOOM_EPS;
        let center_eps = CENTER_EPS / target_zoom.max(1.0);
        let center_changed = (tcx - self.cx.value).hypot(tcy - self.cy.value) > center_eps;
        if !animate || (!zoom_changed && !center_changed) {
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
        let target_log =
            (base_log + f64::from(factor).ln()).clamp(self.min_log_zoom, self.max_log_zoom);
        if target_log == 0. || (target_log < 1.03_f64.ln() && factor < 1.0) {
            self.fly_reset(animate);
            return;
        }
        if (target_log - self.log_zoom.value).abs() < ZOOM_EPS && self.is_identity() {
            return;
        }
        let target_zoom = target_log.exp();
        let (tcx, tcy) = clamp_center_f64(
            anchor_canvas.0 - (su.0 - 0.5) / target_zoom,
            anchor_canvas.1 - (su.1 - 0.5) / target_zoom,
            target_zoom,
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
            center_spring: Spring::Scroll,
            anchor: Some((su, anchor_canvas)),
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
        if target_log == 0. {
            self.fly_reset(animate);
            return;
        }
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

    pub(super) fn step_flight(&mut self, dt: f64, look: Look, target: FlightTarget) -> bool {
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

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, vec2};

    #[test]
    fn a_new_leaf_limit_does_not_pull_the_camera_back_mid_pinch() {
        let mut cam = ViewportMotion::default();
        let anchor = pos2(0.5, 0.5);
        cam.apply_direct_pinch(8., anchor);
        cam.set_max_zoom(2.);
        let shown = cam.zoom_f64();
        cam.apply_direct_pinch(1.01, anchor);
        assert!(cam.zoom_f64() >= shown);
        cam.apply_direct_pinch(0.99, anchor);
        assert!((cam.zoom_f64() - shown * 0.99).abs() < 1e-6);
        cam.settle_direct(1.04, false);
        assert!((cam.zoom_f64() - 2.).abs() < 1e-6);
    }

    #[test]
    fn off_center_pinch_after_pan_crosses_one_without_a_translation_step() {
        let cursor = pos2(0.55, 0.46);
        for samples in [24, 60, 120, 160, 300] {
            let mut cam = ViewportMotion::default();
            cam.frame(pos2(0.49, 0.81), 6.84, false);
            let factor = 0.135_f32.powf(1. / samples as f32);
            for _ in 0..samples {
                let before = cam.center_f64();
                let old_span = 1. / cam.zoom_f64();
                cam.apply_direct_pinch(factor, cursor);
                let after = cam.center_f64();
                let max_shift = 0.5 * (old_span - 1. / cam.zoom_f64()).abs();
                for delta in [after.0 - before.0, after.1 - before.1] {
                    assert!(
                        delta.abs() <= max_shift + 1e-12,
                        "jump of {delta} at {}×",
                        cam.zoom_f64()
                    );
                }
            }
            assert!(cam.zoom() < 1.);
            assert_eq!(cam.center(), pos2(0.5, 0.5));
            cam.settle_direct(1.04, true);
            for _ in 0..samples * 2 {
                let before = cam.zoom_f64();
                let active = cam.step(1. / samples as f32, Look::default());
                assert!((before..=1.).contains(&cam.zoom_f64()));
                if !active {
                    break;
                }
            }
            assert!(cam.is_identity());
        }
    }

    #[test]
    fn reset_keeps_the_same_canvas_point_stationary_until_landing() {
        for hz in [60, 120, 160, 300] {
            for anchor in [pos2(0., 1.), pos2(0.8, 0.35), pos2(1., 0.)] {
                let mut cam = ViewportMotion::default();
                cam.apply_direct_pinch(4.63, anchor);
                cam.fly_reset(true);
                let mut previous = cam.zoom_f64();
                for _ in 0..hz * 2 {
                    let active = cam.step(1. / hz as f32, Look::default());
                    let current = cam.zoom_f64();
                    assert!((1.0..=previous).contains(&current));
                    let pinned = cam.screen_norm_to_canvas_norm(anchor);
                    assert!(
                        (pinned - anchor).length() < 1e-6,
                        "anchor moved to {pinned:?}"
                    );
                    if !active {
                        assert!(
                            (previous - 1.) * 4096. < 0.1,
                            "last frame jumped at {previous}×"
                        );
                        break;
                    }
                    previous = current;
                }
                assert!(cam.is_identity());
            }
        }
    }

    #[test]
    fn reset_during_edge_drag_starts_at_live_pixels_and_can_be_interrupted() {
        let mut cam = ViewportMotion::default();
        let look = Look::default();
        for zoom in [2., 4096., 1e7] {
            cam.snap_identity();
            cam.apply_direct_pinch(zoom, pos2(0., 1.));
            cam.apply_direct_pan(vec2(-0.2, 0.15) / zoom, true);
            let start = cam.overscroll() * cam.zoom();
            assert!(start.x < -0.1 && start.y > 0.1);
            cam.fly_reset(true);
            cam.step(0., look);
            assert!((cam.overscroll() * cam.zoom() - start).length() < 1e-5);
            let mut previous = start.length();
            for _ in 0..12 {
                cam.step(1. / 120., look);
                let offset = (cam.overscroll() * cam.zoom()).length();
                assert!(offset < previous);
                previous = offset;
            }
            let held = cam.zoom_f64();
            cam.apply_direct_pinch(1.05, pos2(0.5, 0.5));
            assert!(!cam.is_animating() && cam.zoom_f64() > held);
            cam.fly_reset(true);
            cam.settle_direct(1.04, false);
            assert!(cam.is_identity());
        }
    }

    #[test]
    fn repeated_wheel_reset_does_not_restart_or_depend_on_selection() {
        let mut a = ViewportMotion::default();
        let anchor = pos2(0.15, 0.85);
        a.apply_direct_pinch(2., anchor);
        let mut b = a;
        a.fly_reset(true);
        for _ in 0..120 {
            b.zoom_by_anchored(0.4, anchor, true);
            b.cancel_frame();
            for cam in [&mut a, &mut b] {
                cam.step(1. / 120., Look::default());
            }
            assert_eq!(a.view_rect(), b.view_rect());
        }
        assert!(b.is_identity());
    }
}
