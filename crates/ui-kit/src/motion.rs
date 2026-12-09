use crate::tokens::Look;
use egui::Context;

mod camera;
mod keyed_fade;
mod presence;
mod scroll;
mod selection;
mod soft;
mod spring;
mod tracks;
mod wave;

#[cfg(test)]
mod tests;

pub use camera::{
    Glide2D, ViewportMotion, clamp_center, rubber_band, rubber_band_center, rubber_band_log_zoom,
    unrubber_band,
};
pub use keyed_fade::{KeyedFade, KeyedFadeSample};
pub use presence::{Presence, PresenceFrame};
pub use selection::{SelectionPresence, SelectionPresenceSample, SingleHandoff};
pub use soft::{SoftClock, SoftScalar};
pub use spring::Spring;
pub use tracks::{ListSelectionFrame, RectTrack, ScalarTrack};
pub use wave::{
    WaveClock, sample_lut, wave_ease, wave_spring, wave_spring_lut, wave_spring_settled,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseOutQuint,
    EaseOutCubic,
    EaseInCubic,
    EaseInOut,
}

impl Easing {
    pub(crate) const fn control_points(self) -> [f32; 4] {
        match self {
            Self::Linear => [0.0, 0.0, 1.0, 1.0],
            Self::EaseOutQuint => [0.23, 1., 0.32, 1.],
            Self::EaseOutCubic => [0.16, 1., 0.30, 1.],
            Self::EaseInCubic => [0.40, 0., 1., 1.],
            Self::EaseInOut => [0.42, 0., 0.58, 1.],
        }
    }

    pub(super) fn at(self, x: f32) -> f32 {
        if matches!(self, Self::Linear) || x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let [x1, y1, x2, y2] = self.control_points();
        let bezier = |x1: f32, y1: f32, t: f32| {
            let u = 1. - t;
            3. * u * u * t * x1 + 3. * u * t * t * y1 + t * t * t
        };
        let (mut lo, mut hi) = (0_f32, 1_f32);
        for _ in 0..18 {
            let mid = f32::midpoint(lo, hi);
            if bezier(x1, x2, mid) < x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        bezier(y1, y2, f32::midpoint(lo, hi))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DurationPreset {
    Fast,
    Normal,
    Smooth,
    Slow,
}

impl DurationPreset {
    pub(super) fn seconds(self, l: Look) -> f32 {
        if l.reduce_motion {
            return 0.;
        }
        (match self {
            Self::Fast => 0.12,
            Self::Normal => 0.22,
            Self::Smooth => 0.34,
            Self::Slow => 0.48,
        }) / l.motion_speed
    }
}

/// Sync egui's built-in style timing (used by floating `ScrollArea` scrollbar fade-in/fade-out
/// and hover expansion) with our single motion timing source in `motion.rs`.
pub fn apply_style_timing(ctx: &Context, l: Look) {
    let time = DurationPreset::Normal.seconds(l);
    ctx.style_mut(|s| {
        s.animation_time = time;
    });
}

/// Compute the optical Gaussian blur radius (in logical points) for a fading element at `opacity`.
/// Returns `0.0` once settled, invisible, under reduced motion, or when fade blur is disabled.
#[must_use]
pub fn fade_blur_radius(l: Look, opacity: f32) -> f32 {
    if l.reduce_motion || !l.motion.blur.enabled || opacity >= 0.995 || opacity <= 0.002 {
        return 0.;
    }
    let defocus = (1. - opacity.clamp(0., 1.)).powf(l.motion.blur.curve.clamp(0.6, 2.5));
    let radius = l.motion.blur.radius * defocus;
    if radius < 0.15 { 0. } else { radius.min(32.) }
}

/// Pure-math timing & scale descriptor consumed by native macOS window transitions.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowTransition {
    pub duration_secs: f64,
    pub scale_from: f32,
    pub bezier: [f32; 4],
    easing: Easing,
}

impl WindowTransition {
    /// Evaluate eased scalar opacity from `from` to `to` at `elapsed_secs` along this transition's
    /// curve. Returns `(value, done)` and guarantees exact landing on `to` once finished.
    #[must_use]
    pub(crate) fn sample_alpha(self, from: f64, to: f64, elapsed_secs: f64) -> (f64, bool) {
        if !elapsed_secs.is_finite()
            || self.duration_secs <= 0.0
            || elapsed_secs >= self.duration_secs
        {
            return (to, true);
        }
        let raw = (elapsed_secs.max(0.0) / self.duration_secs).clamp(0.0, 1.0);
        let eased = f64::from(self.easing.at(raw as f32));
        (from + (to - from) * eased, false)
    }
}

#[must_use]
pub(crate) fn window_transition(l: Look, opening: bool) -> Option<WindowTransition> {
    if l.reduce_motion || !l.motion.overlays.windows {
        return None;
    }
    let preset = if opening {
        DurationPreset::Normal
    } else {
        DurationPreset::Fast
    };
    let duration_secs = f64::from(preset.seconds(l));
    if duration_secs <= 0.001 {
        return None;
    }
    let easing = if opening {
        Easing::EaseOutQuint
    } else {
        Easing::EaseInCubic
    };
    Some(WindowTransition {
        duration_secs,
        scale_from: l.enter_scale.clamp(
            *crate::tokens::ENTER_SCALE.start(),
            *crate::tokens::ENTER_SCALE.end(),
        ),
        bezier: easing.control_points(),
        easing,
    })
}

pub(super) fn now(ctx: &Context) -> f64 {
    ctx.input(|i| i.time)
}

/// Request an immediate repaint only while the application is not occluded.
pub fn request_repaint_if_visible(ctx: &Context) {
    if crate::macos::presentation() != crate::macos::Presentation::Occluded {
        ctx.request_repaint();
    }
}

/// Request a delayed repaint only while the application is not occluded.
pub fn request_repaint_after_if_visible(ctx: &Context, duration: std::time::Duration) {
    if crate::macos::presentation() != crate::macos::Presentation::Occluded {
        ctx.request_repaint_after(duration);
    }
}
