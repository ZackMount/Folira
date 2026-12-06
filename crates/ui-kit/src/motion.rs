use crate::tokens::{Look, look};
use egui::{Context, Id, Rect, pos2};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    EaseOutQuint,
    EaseOutCubic,
    EaseInCubic,
}
impl Easing {
    fn at(self, x: f32) -> f32 {
        if x <= 0. || x >= 1. {
            return x.clamp(0., 1.);
        }
        let (x1, y1, x2, y2) = match self {
            Self::EaseOutQuint => (0.23, 1., 0.32, 1.),
            Self::EaseOutCubic => (0.16, 1., 0.30, 1.),
            Self::EaseInCubic => (0.40, 0., 1., 1.),
        };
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
    fn seconds(self, l: Look) -> f32 {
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
fn now(ctx: &Context) -> f64 {
    ctx.input(|i| i.time)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spring {
    /// Tactile responsive spring for tooltips, hover controls, and selection indicators.
    Snappy,
    /// Smooth organic spring for thumbs, modals, toasts, and QR reveals.
    Smooth,
    /// Critically damped spring (zero overshoot) for scroll-to-target and progress values.
    Scroll,
}
impl Spring {
    fn params(self) -> (f32, f32) {
        match self {
            Self::Snappy => (24., 0.90),
            Self::Smooth => (17., 0.92),
            Self::Scroll => (13., 1.0),
        }
    }
}
#[derive(Clone, Copy)]
struct SpringState {
    value: f32,
    velocity: f32,
    target: f32,
    last_time: f64,
}
impl SpringState {
    fn step(&mut self, time: f64, speed: f32, spring: Spring, eps: f32) -> bool {
        // Closed-form analytical oscillator is unconditionally stable for any dt >= 0.
        let dt = ((time - self.last_time).max(0.) as f32) * speed;
        self.last_time = time;
        if dt <= 0. {
            return (self.value - self.target).abs() <= eps && self.velocity.abs() <= eps * 10.;
        }
        let (omega, zeta) = spring.params();
        let disp = self.value - self.target;
        if zeta >= 0.999 {
            let decay = (-omega * dt).exp();
            let b = self.velocity + omega * disp;
            let new_disp = (disp + b * dt) * decay;
            let new_vel = (self.velocity - b * omega * dt) * decay;
            self.value = self.target + new_disp;
            self.velocity = new_vel;
        } else {
            let wd = omega * (1. - zeta * zeta).sqrt();
            let decay = (-zeta * omega * dt).exp();
            let cos = (wd * dt).cos();
            let sin = (wd * dt).sin();
            let b = (self.velocity + zeta * omega * disp) / wd;
            let new_disp = decay * (disp * cos + b * sin);
            let new_vel = decay
                * ((b * wd - disp * zeta * omega) * cos - (disp * wd + b * zeta * omega) * sin);
            self.value = self.target + new_disp;
            self.velocity = new_vel;
        }
        if (self.value - self.target).abs() <= eps && self.velocity.abs() <= eps * omega {
            self.value = self.target;
            self.velocity = 0.;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy)]
pub struct ScalarTrack {
    from: f32,
    to: f32,
    start: f64,
    duration: f32,
    curve: Easing,
}
impl ScalarTrack {
    fn value(self, time: f64) -> f32 {
        let elapsed = (time - self.start).max(0.) as f32;
        if elapsed >= self.duration {
            return self.to;
        }
        egui::lerp(self.from..=self.to, self.curve.at(elapsed / self.duration))
    }
    #[must_use]
    pub fn sample(
        ctx: &Context,
        id: Id,
        target: f32,
        duration: DurationPreset,
        easing: Easing,
    ) -> f32 {
        Self::sample_from(ctx, id, target, target, duration, easing)
    }
    #[must_use]
    pub fn sample_from(
        ctx: &Context,
        id: Id,
        initial: f32,
        target: f32,
        duration: DurationPreset,
        easing: Easing,
    ) -> f32 {
        Self::drive(
            ctx,
            id,
            initial,
            target,
            duration.seconds(look(ctx)),
            easing,
        )
    }
    fn drive(
        ctx: &Context,
        id: Id,
        initial: f32,
        target: f32,
        duration: f32,
        curve: Easing,
    ) -> f32 {
        let time = now(ctx);
        let value = ctx.data_mut(|d| {
            let t = d.get_temp_mut_or(
                id,
                Self {
                    from: initial,
                    to: initial,
                    start: time,
                    duration: 0.,
                    curve,
                },
            );
            if duration == 0. || t.to.to_bits() != target.to_bits() {
                *t = Self {
                    from: t.value(time),
                    to: target,
                    start: time,
                    duration,
                    curve,
                };
            }
            t.value(time)
        });
        if value.to_bits() != target.to_bits() {
            ctx.request_repaint();
        }
        value
    }
    #[must_use]
    pub fn hover(ctx: &Context, id: Id, on: bool) -> f32 {
        Self::sample(
            ctx,
            id,
            f32::from(on),
            DurationPreset::Fast,
            Easing::EaseOutCubic,
        )
    }
    #[must_use]
    pub fn smooth(ctx: &Context, id: Id, target: f32) -> f32 {
        Self::sample(
            ctx,
            id,
            target,
            DurationPreset::Normal,
            Easing::EaseOutCubic,
        )
    }
    #[must_use]
    pub fn snap(ctx: &Context, id: Id, target: f32) -> f32 {
        Self::drive(ctx, id, target, target, 0., Easing::EaseOutCubic)
    }
    #[must_use]
    pub fn phase(ctx: &Context, active: bool, period_seconds: f32) -> f32 {
        let l = look(ctx);
        if active && !l.reduce_motion && period_seconds > 0. {
            if !crate::macos::is_hidden() {
                ctx.request_repaint();
            }
            let period = f64::from(period_seconds / l.motion_speed);
            ((now(ctx) % period) / period) as f32
        } else {
            0.
        }
    }
    #[must_use]
    pub fn rotation(ctx: &Context, enabled: bool) -> f32 {
        let l = look(ctx);
        if enabled && !l.reduce_motion {
            if !crate::macos::is_hidden() {
                ctx.request_repaint();
            }
            (now(ctx) * f64::from(l.motion_speed) % std::f64::consts::TAU) as f32
        } else {
            0.
        }
    }
    /// Velocity-preserving 0% -> 100% spring for state-to-state (A -> B) motion.
    #[must_use]
    pub fn spring(ctx: &Context, id: Id, target: f32, spring: Spring) -> f32 {
        Self::spring_from(ctx, id, target, target, spring)
    }
    /// Velocity-preserving spring initialized at `initial` on its first frame.
    #[must_use]
    pub fn spring_from(ctx: &Context, id: Id, initial: f32, target: f32, spring: Spring) -> f32 {
        Self::spring_tracked(ctx, id, initial, target, spring).0
    }
    /// Velocity-preserving spring initialized at `initial` on its first frame,
    /// returning `(value, settled)`.
    #[must_use]
    pub fn spring_tracked(
        ctx: &Context,
        id: Id,
        initial: f32,
        target: f32,
        spring: Spring,
    ) -> (f32, bool) {
        let l = look(ctx);
        let time = now(ctx);
        if l.reduce_motion {
            ctx.data_mut(|d| {
                d.insert_temp(
                    id,
                    SpringState {
                        value: target,
                        velocity: 0.,
                        target,
                        last_time: time,
                    },
                );
            });
            return (target, true);
        }
        let eps = if target.abs().max(initial.abs()) > 10. {
            0.05
        } else {
            0.001
        };
        let (value, settled) = ctx.data_mut(|d| {
            let state = d.get_temp_mut_or(
                id,
                SpringState {
                    value: initial,
                    velocity: 0.,
                    target: initial,
                    last_time: time,
                },
            );
            state.target = target;
            let settled = state.step(time, l.motion_speed, spring, eps);
            (state.value, settled)
        });
        if !settled {
            ctx.request_repaint();
        }
        (value, settled)
    }
    /// Arm a critically-damped 0% -> 100% A->B scroll spring from `current` to `target`.
    pub fn start_scroll_spring(ctx: &Context, id: Id, current: f32, target: f32) {
        let l = look(ctx);
        let time = now(ctx);
        let start = if l.reduce_motion || (target - current).abs() <= 0.5 {
            target
        } else {
            current
        };
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                SpringState {
                    value: start,
                    velocity: 0.,
                    target,
                    last_time: time,
                },
            );
        });
        ctx.request_repaint();
    }
    /// Advance an armed scroll spring. Returns `Some(offset)` while gliding (including
    /// the final arrival frame), then clears itself so manual scrolling resumes freely.
    #[must_use]
    pub fn step_scroll_spring(ctx: &Context, id: Id) -> Option<f32> {
        let mut state = ctx.data(|d| d.get_temp::<SpringState>(id))?;
        let l = look(ctx);
        if l.reduce_motion {
            ctx.data_mut(|d| d.remove::<SpringState>(id));
            return Some(state.target);
        }
        let settled = state.step(now(ctx), l.motion_speed, Spring::Scroll, 0.25);
        if settled {
            ctx.data_mut(|d| d.remove::<SpringState>(id));
            Some(state.target)
        } else {
            ctx.data_mut(|d| d.insert_temp(id, state));
            ctx.request_repaint();
            Some(state.value)
        }
    }
    pub fn cancel_scroll_spring(ctx: &Context, id: Id) {
        ctx.data_mut(|d| d.remove::<SpringState>(id));
    }
    pub fn forget(ctx: &Context, id: Id) {
        ctx.data_mut(|d| {
            d.remove::<Self>(id);
            d.remove::<SpringState>(id);
        });
    }
}
pub struct RectTrack;
impl RectTrack {
    #[must_use]
    pub fn sample(
        ctx: &Context,
        id: Id,
        target: Rect,
        animate: bool,
        duration: DurationPreset,
    ) -> Rect {
        let seconds = if animate {
            duration.seconds(look(ctx))
        } else {
            0.
        };
        let axis = |i, v| ScalarTrack::drive(ctx, id.with(i), v, v, seconds, Easing::EaseOutQuint);
        let (x, y, r, b) = (
            axis(0, target.left()),
            axis(1, target.top()),
            axis(2, target.right()),
            axis(3, target.bottom()),
        );
        Rect::from_min_max(pos2(x, y), pos2(r, b))
    }
    /// Velocity-preserving 0% -> 100% spring rect for A -> B indicator transitions.
    #[must_use]
    pub fn spring(ctx: &Context, id: Id, target: Rect, animate: bool, spring: Spring) -> Rect {
        if !animate {
            let time = now(ctx);
            for (i, v) in [target.left(), target.top(), target.right(), target.bottom()]
                .into_iter()
                .enumerate()
            {
                ctx.data_mut(|d| {
                    d.insert_temp(
                        id.with(i),
                        SpringState {
                            value: v,
                            velocity: 0.,
                            target: v,
                            last_time: time,
                        },
                    );
                });
            }
            return target;
        }
        let axis = |i, v| ScalarTrack::spring(ctx, id.with(i), v, spring);
        Rect::from_min_max(
            pos2(axis(0, target.left()), axis(1, target.top())),
            pos2(axis(2, target.right()), axis(3, target.bottom())),
        )
    }
}
#[derive(Clone, Copy, Debug)]
pub struct PresenceFrame {
    pub progress: f32,
    pub opacity: f32,
    pub scale: f32,
    pub slide_y: f32,
    pub alive: bool,
}
impl PresenceFrame {
    #[must_use]
    pub fn offset(self, distance: f32) -> f32 {
        distance * (1. - self.progress)
    }
    #[must_use]
    pub fn flash(self) -> f32 {
        (1. - self.progress).clamp(0., 1.)
    }
}
pub struct Presence;
impl Presence {
    pub(crate) fn deadline(ctx: &Context, seconds: f64) -> f64 {
        now(ctx) + seconds
    }
    pub(crate) fn expired(ctx: &Context, deadline: f64) -> bool {
        let remaining = deadline - now(ctx);
        if remaining <= 0. {
            return true;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(remaining));
        false
    }

    #[must_use]
    pub fn arrive(ctx: &Context, id: Id, animate: bool) -> PresenceFrame {
        let progress = ScalarTrack::sample_from(
            ctx,
            id,
            f32::from(!animate),
            1.,
            DurationPreset::Normal,
            Easing::EaseOutQuint,
        );
        PresenceFrame {
            progress,
            opacity: progress,
            scale: egui::lerp(0.96..=1., progress),
            slide_y: 0.,
            alive: true,
        }
    }

    #[must_use]
    pub fn item_enter(ctx: &Context, id: Id, is_new: bool, slide_px: f32) -> PresenceFrame {
        if !is_new {
            return PresenceFrame {
                progress: 1.,
                opacity: 1.,
                scale: 1.,
                slide_y: 0.,
                alive: true,
            };
        }
        Self::appear_80(ctx, id, true, Spring::Smooth, slide_px)
    }

    pub fn forget(ctx: &Context, id: Id) {
        ScalarTrack::forget(ctx, id);
    }

    /// 80% -> 100% spring presence for appear / disappear transitions (nothing <-> something).
    #[must_use]
    pub fn appear_80(
        ctx: &Context,
        id: Id,
        visible: bool,
        spring: Spring,
        slide_px: f32,
    ) -> PresenceFrame {
        if !visible && ctx.data(|d| d.get_temp::<SpringState>(id).is_none()) {
            return PresenceFrame {
                progress: 0.,
                opacity: 0.,
                scale: 0.80,
                slide_y: slide_px,
                alive: false,
            };
        }
        let raw = ScalarTrack::spring_from(ctx, id, 0., f32::from(visible), spring);
        let clamped = raw.clamp(0., 1.);
        let alive = visible || clamped > 0.002;
        if !alive {
            ctx.data_mut(|d| d.remove::<SpringState>(id));
        }
        PresenceFrame {
            progress: clamped,
            opacity: clamped,
            scale: 0.80 + 0.20 * raw,
            slide_y: slide_px * (1. - raw),
            alive,
        }
    }

    #[must_use]
    pub fn hover_reveal(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        Self::appear_80(ctx, id, visible, Spring::Snappy, 5.)
    }

    #[must_use]
    pub fn tooltip(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        Self::appear_80(ctx, id, visible, Spring::Snappy, 4.)
    }

    /// Gate hover activation behind a strict dwell delay per distinct `target_key`.
    /// Passing `None` resets the dwell timer immediately so layout transitions never flash.
    #[must_use]
    pub fn dwell(
        ctx: &Context,
        id: Id,
        target_key: Option<u64>,
        delay_seconds: f64,
    ) -> Option<u64> {
        #[derive(Clone, Copy)]
        struct Dwell {
            key: u64,
            since: f64,
        }
        let Some(key) = target_key else {
            ctx.data_mut(|d| d.remove::<Dwell>(id));
            return None;
        };
        let time = now(ctx);
        let elapsed = ctx.data_mut(|d| {
            let state = d.get_temp_mut_or(id, Dwell { key, since: time });
            if state.key != key {
                *state = Dwell { key, since: time };
            }
            (time - state.since).max(0.)
        });
        if elapsed >= delay_seconds {
            Some(key)
        } else {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(
                (delay_seconds - elapsed).max(0.016),
            ));
            None
        }
    }

    #[must_use]
    pub fn depart(
        ctx: &Context,
        id: Id,
        duration: DurationPreset,
        scale_from: f32,
        slide_px: f32,
    ) -> PresenceFrame {
        let progress = ScalarTrack::sample_from(ctx, id, 1., 0., duration, Easing::EaseInCubic);
        let alive = progress > 0.001;
        if !alive {
            ctx.data_mut(|d| d.remove::<ScalarTrack>(id));
        }
        PresenceFrame {
            progress,
            opacity: progress,
            scale: egui::lerp(scale_from..=1., progress),
            slide_y: slide_px * (1. - progress),
            alive,
        }
    }

    #[must_use]
    pub fn sample(
        ctx: &Context,
        id: Id,
        visible: bool,
        enter: DurationPreset,
        exit: DurationPreset,
        scale_from: f32,
        slide_px: f32,
    ) -> PresenceFrame {
        if !visible && ctx.data(|d| d.get_temp::<ScalarTrack>(id).is_none()) {
            return PresenceFrame {
                progress: 0.,
                opacity: 0.,
                scale: scale_from,
                slide_y: slide_px,
                alive: false,
            };
        }
        let (duration, easing) = if visible {
            (enter, Easing::EaseOutQuint)
        } else {
            (exit, Easing::EaseInCubic)
        };
        let progress = ScalarTrack::sample_from(ctx, id, 0., f32::from(visible), duration, easing);
        let alive = visible || progress > 0.001;
        if !alive {
            ctx.data_mut(|d| d.remove::<ScalarTrack>(id));
        }
        PresenceFrame {
            progress,
            opacity: progress,
            scale: egui::lerp(scale_from..=1., progress),
            slide_y: slide_px * (1. - progress),
            alive,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Palette, apply};
    fn context(reduce_motion: bool) -> Context {
        let ctx = Context::default();
        let l = Look {
            reduce_motion,
            ..Look::default()
        };
        apply(&ctx, l, Palette::new(true, l.accent));
        ctx
    }
    fn time(ctx: &Context, t: f64) {
        ctx.input_mut(|i| i.time = t);
    }
    #[test]
    fn easing_is_monotone_and_reduced_motion_snaps() {
        for curve in [
            Easing::EaseOutQuint,
            Easing::EaseOutCubic,
            Easing::EaseInCubic,
        ] {
            let values: Vec<_> = (0..=100).map(|i| curve.at(i as f32 / 100.)).collect();
            assert!(values.is_sorted());
            assert!(values[0].abs() < f32::EPSILON && (values[100] - 1.).abs() < f32::EPSILON);
        }
        let ctx = context(true);
        assert!(
            (ScalarTrack::sample_from(
                &ctx,
                Id::NULL,
                0.,
                1.,
                DurationPreset::Slow,
                Easing::EaseOutQuint
            ) - 1.)
                .abs()
                < f32::EPSILON
        );
    }
    #[test]
    fn presence_uses_distinct_exit_and_terminates() {
        let ctx = context(false);
        let sample = |t, on| {
            time(&ctx, t);
            Presence::sample(
                &ctx,
                Id::NULL,
                on,
                DurationPreset::Normal,
                DurationPreset::Normal,
                0.96,
                10.,
            )
        };
        assert!(sample(0., true).alive);
        let entering = sample(0.11, true);
        assert!(entering.opacity > 0.9);
        assert!(sample(1., false).alive);
        let leaving = sample(1.11, false);
        assert!(leaving.opacity > 0.4 && leaving.opacity < 0.9);
        assert!(!sample(2., false).alive);
    }
    #[test]
    fn snap_cancels_pending_rect() {
        let ctx = context(false);
        let a = Rect::from_min_size(pos2(0., 0.), egui::Vec2::splat(20.));
        let b = a.translate(egui::vec2(90., 3.));
        let track = |r, on| RectTrack::sample(&ctx, Id::NULL, r, on, DurationPreset::Smooth);
        assert_eq!(track(a, true), a);
        assert_eq!(track(b, true), a);
        assert_eq!(track(b, false), b);
        assert_eq!(track(b, true), b);
    }
    #[test]
    fn dwell_waits_full_delay_and_resets_on_target_change() {
        let ctx = context(false);
        let id = Id::new("dwell-test");
        time(&ctx, 1.0);
        assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), None);
        time(&ctx, 1.30);
        assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), None);
        time(&ctx, 1.46);
        assert_eq!(Presence::dwell(&ctx, id, Some(10), 0.45), Some(10));
        // Switching to a new target restarts the full delay (no instant flash).
        time(&ctx, 1.50);
        assert_eq!(Presence::dwell(&ctx, id, Some(20), 0.45), None);
        time(&ctx, 1.96);
        assert_eq!(Presence::dwell(&ctx, id, Some(20), 0.45), Some(20));
        // Clearing resets immediately.
        assert_eq!(Presence::dwell(&ctx, id, None, 0.45), None);
    }
    #[test]
    fn scroll_spring_glides_full_zero_to_hundred_percent_and_settles() {
        let ctx = context(false);
        let id = Id::new("scroll-spring-test");
        time(&ctx, 0.0);
        ScalarTrack::start_scroll_spring(&ctx, id, 100., 600.);
        assert!((ScalarTrack::step_scroll_spring(&ctx, id).unwrap() - 100.).abs() < 0.01);
        let mut prev = 100.;
        for step in 1..=20 {
            time(&ctx, f64::from(step) * 0.03);
            if let Some(v) = ScalarTrack::step_scroll_spring(&ctx, id) {
                assert!(v >= prev && v <= 600.01, "step={step} prev={prev} v={v}");
                prev = v;
            }
        }
        for step in 21..=60 {
            time(&ctx, f64::from(step) * 0.03);
            if let Some(v) = ScalarTrack::step_scroll_spring(&ctx, id) {
                prev = v;
            }
        }
        assert!((prev - 600.).abs() < 0.01);
        assert_eq!(ScalarTrack::step_scroll_spring(&ctx, id), None);
    }
    #[test]
    fn appear_80_starts_at_eighty_percent_scale_and_exits_cleanly() {
        let ctx = context(false);
        let id = Id::new("appear-80-test");
        time(&ctx, 0.0);
        let first = Presence::appear_80(&ctx, id, true, Spring::Smooth, 6.);
        assert!((first.scale - 0.80).abs() < 0.01);
        assert!(first.alive);
        for step in 1..=35 {
            time(&ctx, f64::from(step) * 0.02);
            let _ = Presence::appear_80(&ctx, id, true, Spring::Smooth, 6.);
        }
        let settled = Presence::appear_80(&ctx, id, true, Spring::Smooth, 6.);
        assert!((settled.scale - 1.0).abs() < 0.01 && (settled.opacity - 1.0).abs() < 0.01);
        let mut alive = true;
        for step in 36..=80 {
            time(&ctx, f64::from(step) * 0.02);
            alive = Presence::appear_80(&ctx, id, false, Spring::Smooth, 6.).alive;
        }
        assert!(!alive);
    }
}
