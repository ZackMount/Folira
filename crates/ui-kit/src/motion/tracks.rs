use super::scroll::ListGlideState;
use super::spring::{Spring, SpringState};
use super::{DurationPreset, Easing, now, request_repaint_if_visible};
use crate::tokens::look;
use egui::{Context, Id, Rect, pos2};

#[derive(Clone, Copy)]
pub struct ScalarTrack {
    from: f32,
    to: f32,
    start: f64,
    duration: f32,
    curve: Easing,
}

/// Output of [`ScalarTrack::glide_list_selection`]: gliding content Y (`f64` for multi-million-row
/// exactness) plus signed velocity for motion-reactive indicator geometry (zero flashing).
#[derive(Clone, Copy, Debug)]
pub struct ListSelectionFrame {
    pub y: f64,
    /// Normalized signed vertical velocity in `-1.0..=1.0`, relaxing cleanly to `0.0` at rest.
    pub velocity_norm: f32,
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

    pub(super) fn drive(
        ctx: &Context,
        id: Id,
        initial: f32,
        target: f32,
        duration: f32,
        curve: Easing,
    ) -> f32 {
        let time = now(ctx);
        let duration = if super::can_repaint() { duration } else { 0. };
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
            request_repaint_if_visible(ctx);
        }
        value
    }

    #[must_use]
    pub fn hover(ctx: &Context, id: Id, on: bool) -> f32 {
        let l = look(ctx);
        let target = f32::from(on);
        if !l.motion.lists.hover_transitions {
            return Self::snap(ctx, id, target);
        }
        Self::sample(ctx, id, target, DurationPreset::Fast, Easing::EaseOutCubic)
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

    /// Reset before retargeting from the last value actually painted.
    pub fn set(ctx: &Context, id: Id, value: f32) {
        Self::drive(ctx, id, value, value, 0., Easing::EaseOutCubic);
    }

    #[must_use]
    pub fn snap(ctx: &Context, id: Id, target: f32) -> f32 {
        Self::set(ctx, id, target);
        target
    }

    #[must_use]
    pub fn phase(ctx: &Context, active: bool, period_seconds: f32) -> f32 {
        let l = look(ctx);
        if active && !l.reduce_motion && period_seconds > 0. {
            // Pace ambient indeterminate bars at ~30 FPS only while Active (0 FPS in background).
            if crate::macos::presentation() == crate::macos::Presentation::Active {
                ctx.request_repaint_after(std::time::Duration::from_millis(33));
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
            if crate::macos::presentation() == crate::macos::Presentation::Active {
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
    /// snapping immediately to `target` when `animate` is `false` (e.g. during live resize).
    #[must_use]
    pub fn spring_tracked_if(
        ctx: &Context,
        id: Id,
        initial: f32,
        target: f32,
        spring: Spring,
        animate: bool,
    ) -> (f32, bool) {
        let (time, dt) = ctx.input(|i| (i.time, i.unstable_dt));
        let l = look(ctx);
        if !animate || l.reduce_motion || !super::can_repaint() {
            ctx.data_mut(|d| {
                d.insert_temp(
                    id,
                    SpringState {
                        value: f64::from(target),
                        velocity: 0.,
                        target: f64::from(target),
                        last_time: time,
                    },
                );
            });
            return (target, true);
        }
        let target64 = f64::from(target);
        let initial64 = f64::from(initial);
        let eps = if target64.abs().max(initial64.abs()) > 10. {
            0.05
        } else {
            0.001
        };
        let (value, settled) = ctx.data_mut(|d| {
            let state = d.get_temp_mut_or(
                id,
                SpringState {
                    value: initial64,
                    velocity: 0.,
                    target: initial64,
                    // A new list item and the row it replaces must advance by
                    // the same first step, including the idle cap below.
                    last_time: if spring == Spring::ListSelection {
                        time - f64::from(dt)
                    } else {
                        time
                    },
                },
            );
            // When a previously settled spring receives a brand-new target after sitting idle,
            // cap the wake delta to one 60 Hz frame so motion launches immediately without a
            // multi-second idle gap teleporting straight to the target.
            let was_settled = (state.value - state.target).abs() <= eps && state.velocity == 0.;
            if was_settled && state.target.to_bits() != target64.to_bits() {
                state.last_time = state.last_time.max(time - (1.0 / 60.0));
            }
            state.target = target64;
            let settled = state.step(time, l, spring, eps);
            (state.value as f32, settled)
        });
        if !settled {
            request_repaint_if_visible(ctx);
        }
        (value, settled)
    }

    /// Clear a cached spring so its next appearance initializes freshly at its target height.
    pub fn clear_spring(ctx: &Context, id: Id) {
        ctx.data_mut(|d| d.remove::<SpringState>(id));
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
        Self::spring_tracked_if(ctx, id, initial, target, spring, true)
    }

    pub fn forget(ctx: &Context, id: Id) {
        ctx.data_mut(|d| {
            d.remove::<Self>(id);
            d.remove::<SpringState>(id);
            d.remove::<ListGlideState>(id);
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
                            value: f64::from(v),
                            velocity: 0.,
                            target: f64::from(v),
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

    pub fn forget(ctx: &Context, id: Id) {
        for i in 0..4usize {
            ScalarTrack::forget(ctx, id.with(i));
        }
    }
}
