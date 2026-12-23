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
        self.unscaled_seconds() / l.motion_speed
    }

    /// For a shared clock that already applies motion speed and reduced motion.
    #[must_use]
    pub const fn unscaled_seconds(self) -> f32 {
        match self {
            Self::Fast => 0.12,
            Self::Normal => 0.22,
            Self::Smooth => 0.34,
            Self::Slow => 0.48,
        }
    }
}

/// Keep a reflow gap covered until its moving neighbours have settled.
#[must_use]
pub fn underlay_opacity(elapsed: f32) -> f32 {
    (1. - (elapsed - 0.4) / 0.2).clamp(0., 1.)
}

/// Sample a staggered change in a virtual table. All rows in one batch
/// share a clock, with no individual spring allocations.
#[derive(Clone, Copy)]
pub struct RowDeparture {
    pub remaining: f32,
    pub opacity: f32,
    pub shift: f32,
}

impl WaveClock {
    fn glide(self, ctx: &Context, delay: f32) -> Option<f32> {
        let elapsed = self.elapsed(ctx)?;
        let t = wave_ease(
            elapsed,
            delay,
            DurationPreset::Normal.unscaled_seconds(),
            Easing::EaseOutCubic,
        );
        (t < 1.).then_some(t)
    }

    #[must_use]
    pub fn row_arrival(self, ctx: &Context, rank: usize, distance: f32) -> Option<(f32, f32)> {
        let opacity = self.glide(ctx, (rank as f32 * 0.013).min(0.090))?;
        Some((opacity, distance * (1. - opacity)))
    }

    #[must_use]
    pub fn row_departure(self, ctx: &Context, rank: usize) -> Option<RowDeparture> {
        let t = self.glide(ctx, (rank as f32 * 0.018).min(0.056))?;
        let remaining = 1. - t;
        Some(RowDeparture {
            remaining,
            opacity: remaining.powf(1.35),
            shift: -8. * t,
        })
    }

    #[must_use]
    pub fn fade_out(self, ctx: &Context) -> Option<f32> {
        self.glide(ctx, 0.)
            .map(|progress| (1. - progress).powf(1.2))
    }
}

#[must_use]
pub fn smoothstep(t: f32, edge0: f32, edge1: f32) -> f32 {
    let x = ((t - edge0) / (edge1 - edge0)).clamp(0., 1.);
    x * x * (3. - 2. * x)
}

/// Transient focus highlight for a jump to a setting. Under Reduce Motion
/// the resting portion needs only one wakeup, at the start of its fade.
#[derive(Clone, Copy, Default)]
pub struct SpotlightPulse(f64);

impl SpotlightPulse {
    const SECONDS: f64 = 2.6;

    #[must_use]
    pub fn start(ctx: &Context) -> Self {
        ctx.request_repaint();
        Self(now(ctx))
    }

    #[must_use]
    pub fn sample(self, ctx: &Context) -> Option<f32> {
        let elapsed = (now(ctx) - self.0).max(0.);
        let remaining = Self::SECONDS - elapsed;
        if remaining <= 0. {
            return None;
        }
        if crate::tokens::look(ctx).reduce_motion {
            if elapsed < 2. {
                request_repaint_after_if_visible(
                    ctx,
                    std::time::Duration::from_secs_f64(2. - elapsed),
                );
            } else {
                request_repaint_if_visible(ctx);
            }
            return Some((remaining / 0.6).min(1.) as f32 * 0.88);
        }
        request_repaint_if_visible(ctx);
        let intensity = if elapsed < 0.16 {
            (elapsed / 0.16) as f32
        } else if elapsed < 1.8 {
            let phase = (elapsed - 0.16) * std::f64::consts::TAU * 1.15;
            0.78 + 0.22 * phase.cos() as f32
        } else {
            (remaining / (Self::SECONDS - 1.8)) as f32
        };
        Some(intensity)
    }
}

const FEEDBACK_SECS: f64 = 3.;

/// Timestamped action feedback starts with the successful action, even
/// when its control is in a hidden panel or a different viewport.
#[derive(Default, Clone, Copy)]
pub struct Feedback(Option<f64>);

impl Feedback {
    #[must_use]
    pub fn start(ctx: &Context) -> Self {
        ctx.request_repaint();
        Self(Some(Presence::deadline(ctx, FEEDBACK_SECS)))
    }

    #[must_use]
    pub fn active(self, ctx: &Context) -> bool {
        self.0.is_some_and(|until| !Presence::expired(ctx, until))
    }
}

/// Both sides of a transition share a clock. Replacing the transition
/// also drops its timing state, including midway through an interruption.
#[derive(Clone, Copy)]
pub(crate) struct Crossfade {
    phase: Phase,
    turn: Option<PageTurn>,
}

#[derive(Clone, Copy)]
struct PageTurn {
    arrival: PresenceFrame,
    departure: PresenceFrame,
}

impl Crossfade {
    const PAGE_DURATION: DurationPreset = DurationPreset::Normal;

    pub(crate) fn new(ctx: &Context, duration: DurationPreset) -> Self {
        Self {
            phase: Phase::start(now(ctx), duration, crate::tokens::look(ctx)),
            turn: None,
        }
    }

    fn progress(self, ctx: &Context) -> f32 {
        let l = crate::tokens::look(ctx);
        if l.reduce_motion || !l.motion.pages.page_transitions || !can_repaint() {
            return 1.;
        }
        let progress = self.phase.value(now(ctx), Easing::Linear);
        if progress < 1. {
            request_repaint_if_visible(ctx);
        }
        progress
    }

    pub(crate) fn enter(self, ctx: &Context, travel: f32) -> PresenceFrame {
        let u = self.progress(ctx);
        let mut frame = Presence::enter_at(u, travel);
        if let Some(turn) = self.turn {
            frame.slide_y *= turn.arrival.slide_y;
            if crate::tokens::look(ctx).motion.blur.enabled {
                // Clear the inherited exit blur before the two surfaces
                // trade dominance. The destination stays sharp thereafter.
                frame.blur_radius =
                    turn.arrival.blur_radius * (1. - Easing::EaseOutQuint.at((2. * u).min(1.)));
            }
            frame.opacity = egui::lerp(turn.arrival.opacity..=1., frame.opacity);
        }
        frame
    }

    pub(crate) fn depart(self, ctx: &Context, scale: f32, travel: f32) -> PresenceFrame {
        let u = self.progress(ctx);
        let mut frame = Presence::depart_at(ctx, u, scale, travel);
        if let Some(turn) = self.turn {
            frame.slide_y += (travel - frame.slide_y) * turn.departure.slide_y;
            if crate::tokens::look(ctx).motion.blur.enabled {
                frame.blur_radius = frame
                    .blur_radius
                    .max(turn.departure.blur_radius * frame.opacity);
            }
            frame.opacity *= turn.departure.opacity;
            frame.alive &= frame.opacity > 0.001;
        }
        frame
    }

    // Swap the current poses, not the curves. Playing the exit backwards
    // makes the returning page accelerate from rest and stay blurred.
    pub(crate) fn reverse(self, ctx: &Context) -> Self {
        let arrival = self.depart(ctx, 1., 1.);
        let departure = self.enter(ctx, 1.);
        let mut phase = Phase::start(now(ctx), Self::PAGE_DURATION, crate::tokens::look(ctx));
        // Invert the outgoing opacity (1 - t)^2 so a partial trip back
        // doesn't spend a whole transition crossing a few points.
        phase.span *= 1. - f64::from(arrival.opacity).sqrt();
        Self {
            phase,
            turn: Some(PageTurn { arrival, departure }),
        }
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

/// Large result surfaces need a shallower zoom than a floating menu so
/// text stays aligned with the persistent column headers.
pub(crate) fn list_content_scale(look: Look, opacity: f32) -> f32 {
    egui::lerp(look.enter_scale.max(0.99)..=1., opacity)
}

/// A list is revealed from its anchor. Reversals start at the visible
/// fraction instead of restarting an entrance from zero.
pub(crate) fn popup_frame(
    ctx: &Context,
    id: egui::Id,
    visible: bool,
    animate: bool,
) -> PresenceFrame {
    let l = crate::tokens::look(ctx);
    let to = f32::from(visible);
    let alpha = if animate && !l.reduce_motion && l.motion.overlays.overlays {
        let (duration, curve) = if visible {
            (DurationPreset::Normal, Easing::EaseOutCubic)
        } else {
            (DurationPreset::Fast, Easing::EaseInOut)
        };
        ScalarTrack::sample_from(ctx, id, 0., to, duration, curve)
    } else {
        ScalarTrack::snap(ctx, id, to)
    };
    PresenceFrame {
        progress: 1. - (1. - alpha).powi(2),
        opacity: alpha,
        scale: egui::lerp(l.enter_scale..=1., alpha),
        slide_y: (1. - alpha) * 8. * l.motion.overlays.slide_distance,
        blur_radius: fade_blur_radius(l, alpha),
        alive: visible || alpha > 0.002,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowDismissal {
    pub duration_secs: f64,
}
impl WindowDismissal {
    pub(crate) fn sample_alpha(self, from: f64, elapsed: f64) -> (f64, bool) {
        if !elapsed.is_finite() || elapsed >= self.duration_secs {
            return (0., true);
        }
        let u = (elapsed.max(0.) / self.duration_secs) as f32;
        (from * (1. - f64::from(Easing::EaseInOut.at(u))), false)
    }
}
pub(crate) fn window_dismissal(l: Look) -> Option<WindowDismissal> {
    if l.reduce_motion || !l.motion.overlays.windows {
        return None;
    }
    Some(WindowDismissal {
        duration_secs: f64::from(DurationPreset::Fast.seconds(l)),
    })
}

/// A navigation event, including coalesced workspace shortcuts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageChange {
    pub from: usize,
    pub to: usize,
    pub direction: f32,
}

impl PageChange {
    pub(crate) fn between(from: usize, to: usize) -> Option<Self> {
        (from != to).then_some(Self {
            from,
            to,
            direction: if to > from { 1. } else { -1. },
        })
    }
}

/// The axis is a layout decision. All page hosts share the same travel
/// fraction, clock and curve, even when the destination has a different size.
impl Crossfade {
    pub(crate) fn page(ctx: &Context, change: PageChange, span: egui::Vec2) -> (Self, egui::Vec2) {
        let travel =
            span * (0.18 * change.direction * crate::tokens::look(ctx).motion.pages.page_travel);
        (Self::new(ctx, Self::PAGE_DURATION), travel)
    }

    pub(crate) fn content(ctx: &Context) -> (Self, egui::Vec2) {
        let travel = egui::vec2(0., 7. * crate::tokens::look(ctx).motion.pages.page_travel);
        (Self::new(ctx, DurationPreset::Normal), travel)
    }

    pub(crate) fn coalesce_content(ctx: &Context, last_switch: &mut f64) -> bool {
        let time = now(ctx);
        time - std::mem::replace(last_switch, time) < 0.085
    }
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
