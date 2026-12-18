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

/// Both sides of a transition share a clock. Replacing the transition
/// also drops its timing state, including midway through an interruption.
#[derive(Clone, Copy)]
pub(crate) struct Crossfade {
    start: f64,
    duration: f32,
}

impl Crossfade {
    pub(crate) fn new(ctx: &Context, duration: DurationPreset) -> Self {
        Self {
            start: now(ctx),
            duration: duration.seconds(crate::tokens::look(ctx)),
        }
    }

    fn progress(self, ctx: &Context) -> f32 {
        let l = crate::tokens::look(ctx);
        if self.duration == 0.
            || l.reduce_motion
            || !l.motion.pages.page_transitions
            || !can_repaint()
        {
            return 1.;
        }
        let progress = ((now(ctx) - self.start) as f32 / self.duration).clamp(0., 1.);
        if progress < 1. {
            request_repaint_if_visible(ctx);
        }
        progress
    }

    pub(crate) fn enter(self, ctx: &Context, travel: f32) -> PresenceFrame {
        Presence::enter_at(self.progress(ctx), travel)
    }

    pub(crate) fn depart(self, ctx: &Context, scale: f32, travel: f32) -> PresenceFrame {
        Presence::depart_at(ctx, self.progress(ctx), scale, travel)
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

// A covered window can still receive a state change. Finish finite transitions
// on that pass because AppKit may not deliver another frame until it is exposed.
fn can_repaint() -> bool {
    crate::macos::presentation() != crate::macos::Presentation::Occluded
}

/// Request an immediate repaint only while the application is not occluded.
pub fn request_repaint_if_visible(ctx: &Context) {
    if can_repaint() {
        ctx.request_repaint();
    }
}

/// Request a delayed repaint only while the application is not occluded.
pub fn request_repaint_after_if_visible(ctx: &Context, duration: std::time::Duration) {
    if can_repaint() {
        ctx.request_repaint_after(duration);
    }
}

/// Fade controls in as their full rectangle clears the neighboring rows.
pub(crate) fn row_reveal_opacity(revealed: f32, height: f32, gap: f32) -> f32 {
    let margin = gap * 0.5;
    Easing::EaseInOut.at(((revealed - height + margin) / (gap + margin)).clamp(0., 1.))
}

/// Text occupying the same slot must disappear before its replacement appears.
pub(crate) fn replacement_alpha(progress: f32, incoming: bool) -> f32 {
    let progress = if incoming { progress } else { 1. - progress };
    (2. * progress - 1.).clamp(0., 1.)
}

/// The container already supplies the overall fade. Only suppress a
/// row's remaining opacity where the centered card covers its text.
pub(crate) fn handoff_row_alpha(progress: f32, height: f32, band: f32, row: egui::Rect) -> f32 {
    let clearance = (row.center().y - height * 0.5).abs() - f32::midpoint(row.height(), band);
    let clear = (clearance / row.height()).clamp(0., 1.);
    let covered = replacement_alpha(progress, true) / progress.max(f32::EPSILON);
    egui::lerp(covered..=1., clear)
}

/// The display clock advances even when the application isn't repainting.
/// Keep the same presets and curves as the context-driven tracks.
#[derive(Clone, Copy, Default)]
pub(crate) struct Phase {
    start: f64,
    span: f64,
}

impl Phase {
    pub fn start(now: f64, preset: DurationPreset, look: Look) -> Self {
        Self {
            start: now,
            span: f64::from(preset.seconds(look)),
        }
    }

    // EaseInOut is symmetric. Reversing the current phase keeps the last
    // painted card visible if Back is pressed during lift-off.
    pub fn reversed(self, now: f64) -> Self {
        let remaining = (self.end() - now).clamp(0., self.span);
        Self {
            start: now - remaining,
            span: self.span,
        }
    }

    pub fn end(self) -> f64 {
        self.start + self.span
    }

    pub fn value(self, time: f64, curve: Easing) -> f32 {
        if self.span <= 0. || time >= self.end() {
            return 1.;
        }
        curve.at(((time - self.start) / self.span).max(0.) as f32)
    }
}

pub(crate) struct DisplayRect {
    from: egui::Rect,
    pub target: egui::Rect,
    phase: Phase,
}

impl DisplayRect {
    pub fn fixed(rect: egui::Rect) -> Self {
        Self {
            from: rect,
            target: rect,
            phase: Phase::default(),
        }
    }

    pub fn retarget(&mut self, now: f64, rect: egui::Rect, phase: Phase) {
        if rect != self.target {
            *self = Self {
                from: self.sample(now),
                target: rect,
                phase,
            };
        }
    }

    pub fn sample(&self, time: f64) -> egui::Rect {
        let progress = self.phase.value(time, Easing::EaseOutQuint);
        if progress >= 1. {
            return self.target;
        }
        egui::Rect::from_min_max(
            self.from.min.lerp(self.target.min, progress),
            self.from.max.lerp(self.target.max, progress),
        )
    }

    // The stationary row takes over the last part of the same movement.
    // The native shadow dissolves only once the parent is painted underneath.
    pub fn handoff_opacity(&self, time: f64) -> f32 {
        let end = self.phase.value(time, Easing::Linear);
        1. - Easing::EaseInOut.at(((end - 0.8) / 0.2).clamp(0., 1.))
    }

    pub fn end(&self) -> f64 {
        self.phase.end()
    }
}
