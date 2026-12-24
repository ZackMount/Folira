use super::{
    CENTER_EPS, CameraMode, Look, OVERVIEW_EPS, Scalar64, Spring, ViewportMotion, clamp_center_f64,
};
use egui::Pos2;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Framing {
    pub(super) log_zoom: f64,
    start_log: f64,
    anchor: (f64, f64),
    start: (f64, f64),
    end: (f64, f64),
    remaining: Scalar64,
}

impl Framing {
    fn overview(self) -> bool {
        self.log_zoom == 0.
    }
}

impl ViewportMotion {
    #[must_use]
    pub fn is_framing(&self) -> bool {
        // A return to the overview has no selection to track or cancel.
        matches!(self.mode, CameraMode::Frame(f) if !f.overview())
    }

    /// Keep the current presentation when the selection changes during a flight.
    pub fn cancel_frame(&mut self) {
        if self.is_framing() {
            self.mode = CameraMode::Idle;
        }
    }

    /// Normalized visible windows at the two ends of the current flight.
    #[must_use]
    pub fn frame_windows(&self) -> Option<[egui::Rect; 2]> {
        let CameraMode::Frame(f) = self.mode else {
            return None;
        };
        let window = |log_zoom: f64, offset: (f64, f64)| {
            let side = (-log_zoom).exp();
            let center = Pos2::new(
                (f.anchor.0 - offset.0 * side) as f32,
                (f.anchor.1 - offset.1 * side) as f32,
            );
            egui::Rect::from_center_size(center, egui::Vec2::splat(side as f32))
        };
        Some([window(f.start_log, f.start), window(f.log_zoom, f.end)])
    }

    /// Animate the target's screen position and the absolute zoom with a single spring.
    /// Independent canvas-center and zoom springs can magnify the remaining pan error
    /// enough to send a visible target offscreen before it comes back.
    pub fn frame(&mut self, center: Pos2, zoom: f32, animate: bool) {
        let anchor = (f64::from(center.x), f64::from(center.y));
        let log_zoom = f64::from(zoom)
            .ln()
            .clamp(self.min_log_zoom, self.max_log_zoom);
        if log_zoom > 0. {
            self.frame_at(anchor, log_zoom, animate);
        } else {
            self.fly_reset(animate);
        }
    }

    fn frame_at(&mut self, anchor: (f64, f64), log_zoom: f64, animate: bool) {
        let end_zoom = log_zoom.exp();
        let start_zoom = self.zoom_f64();
        let dest = clamp_center_f64(anchor.0, anchor.1, end_zoom);
        let target = Framing {
            log_zoom,
            start_log: self.log_zoom.value,
            anchor,
            start: (
                (anchor.0 - self.cx.value) * start_zoom,
                (anchor.1 - self.cy.value) * start_zoom,
            ),
            end: (
                (anchor.0 - dest.0) * end_zoom,
                (anchor.1 - dest.1) * end_zoom,
            ),
            remaining: Scalar64::at(1.),
        };
        let distance = (self.cx.value - dest.0).hypot(self.cy.value - dest.1) * end_zoom;
        if animate
            && (target.overview()
                || distance > CENTER_EPS
                || (self.log_zoom.value - log_zoom).abs() > super::ZOOM_EPS)
        {
            self.mode = CameraMode::Frame(target);
        } else {
            self.land_frame(target);
        }
    }

    /// Keep the fixed point of the current view and the overview stationary.
    /// Both edges then follow the same zoom spring, including on the last frame.
    pub fn fly_reset(&mut self, animate: bool) {
        if !animate || self.is_identity() {
            self.snap_identity();
            return;
        }
        if matches!(self.mode, CameraMode::Frame(f) if f.overview()) {
            return;
        }
        let half = 0.5 / self.zoom_f64();
        let anchor = if half < 0.5 {
            // Clamp only the pivot. An inherited pan overhang is part of the
            // starting screen offset, even at extreme zoom.
            let pivot = |c: f64| ((c - half) / (1. - 2. * half)).clamp(0., 1.);
            (pivot(self.cx.value), pivot(self.cy.value))
        } else {
            (0.5, 0.5)
        };
        self.frame_at(anchor, 0., true);
    }

    pub(super) fn land_frame(&mut self, target: Framing) {
        let (x, y) = clamp_center_f64(target.anchor.0, target.anchor.1, target.log_zoom.exp());
        self.log_zoom = Scalar64::at(target.log_zoom);
        self.cx = Scalar64::at(x);
        self.cy = Scalar64::at(y);
        self.mode = CameraMode::Idle;
    }

    pub(super) fn step_frame(&mut self, dt: f64, look: Look, mut target: Framing) -> bool {
        let dx = target.start.0 - target.end.0;
        let dy = target.start.1 - target.end.1;
        let dz = target.start_log - target.log_zoom;
        let distance = dx.abs().max(dy.abs()).max(dz.abs());
        let tolerance = if target.overview() {
            OVERVIEW_EPS / distance.max(OVERVIEW_EPS)
        } else {
            CENTER_EPS / distance.max(1.)
        };
        if target
            .remaining
            .step_with(0., dt, Spring::Layout, tolerance, look)
        {
            self.land_frame(target);
            return false;
        }
        let u = target.remaining.value;
        self.log_zoom = Scalar64::at(target.log_zoom + dz * u);
        let z = self.zoom_f64();
        let x = target.anchor.0 - (target.end.0 + dx * u) / z;
        let y = target.anchor.1 - (target.end.1 + dy * u) / z;
        let (x, y) = if target.overview() {
            (x, y)
        } else {
            clamp_center_f64(x, y, z)
        };
        self.cx = Scalar64::at(x);
        self.cy = Scalar64::at(y);
        self.mode = CameraMode::Frame(target);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(m: &ViewportMotion, anchor: Pos2) -> (f64, f64) {
        let (x, y) = m.center_f64();
        (
            0.5 + (f64::from(anchor.x) - x) * m.zoom_f64(),
            0.5 + (f64::from(anchor.y) - y) * m.zoom_f64(),
        )
    }

    #[test]
    fn framing_a_visible_file_never_sends_it_offscreen_or_reverses() {
        for hz in [60, 120, 160, 300] {
            for (x, y, zoom) in [(0.89, 0.6, 26.), (0.04, 0.97, 12.), (0.966, 0.11, 4096.)] {
                let target = Pos2::new(x, y);
                let mut camera = ViewportMotion::new(1e9);
                let mut last = screen(&camera, target);
                camera.frame(target, zoom, true);
                for _ in 0..hz * 2 {
                    let active = camera.step(1. / hz as f32, Look::default());
                    let at = screen(&camera, target);
                    for (from, to) in [(last.0, at.0), (last.1, at.1)] {
                        assert!((0.0..=1.0).contains(&to));
                        assert!((to - 0.5).abs() <= (from - 0.5).abs() + 1e-9);
                    }
                    last = at;
                    if !active {
                        break;
                    }
                }
                assert!(!camera.is_animating());
                assert!((camera.zoom() - zoom).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn retarget_uses_the_live_view_and_an_absolute_destination() {
        let mut camera = ViewportMotion::new(1e9);
        camera.frame(Pos2::new(0.2, 0.7), 300., true);
        for _ in 0..14 {
            camera.step(1. / 160., Look::default());
        }
        let before = (camera.center_f64(), camera.zoom_f64());
        let next = Pos2::new(0.72, 0.3);
        camera.frame(next, 8., true);
        assert_eq!(before, (camera.center_f64(), camera.zoom_f64()));
        assert_eq!(camera.target_zoom(), 8.);
        camera.settle_direct(1.04, false);
        assert_eq!(camera.center(), next);
        assert_eq!(camera.zoom(), 8.);
        assert!(!camera.is_animating());
        camera.frame(Pos2::new(0.1, 0.6), 1., false);
        assert!(camera.is_identity());
    }
}
