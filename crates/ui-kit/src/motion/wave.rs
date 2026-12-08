use super::spring::Spring;
use super::{Easing, now};
use crate::tokens::look;
use egui::Context;

/// Monotonic animation clock scaled by `Look::motion_speed` for zero-allocation staggered waves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WaveClock {
    start: f64,
    speed: f32,
}

impl WaveClock {
    /// Start a new wave clock, or return `None` when reduced motion is enabled.
    /// Seeds one 60 Hz frame lead (`1/60 s`) so the launch frame already shows crisp motion.
    #[must_use]
    pub fn start(ctx: &Context) -> Option<Self> {
        let l = look(ctx);
        if l.reduce_motion {
            return None;
        }
        Some(Self {
            start: now(ctx) - (1.0 / 60.0),
            speed: l.motion_speed.max(0.05),
        })
    }

    /// Scaled elapsed seconds since start, or `None` if reduced motion was toggled on.
    #[must_use]
    pub fn elapsed(self, ctx: &Context) -> Option<f32> {
        if look(ctx).reduce_motion {
            return None;
        }
        Some(((now(ctx) - self.start).max(0.0) * f64::from(self.speed)) as f32)
    }
}

/// Closed-form unit step response (`0.0 -> 1.0`, gently overshooting for underdamped springs)
/// at `elapsed_secs` after `delay_secs`. Returns `0.0` before `delay_secs` and snaps cleanly to
/// `1.0` once settled.
#[must_use]
pub fn wave_spring(elapsed_secs: f32, delay_secs: f32, spring: Spring) -> f32 {
    let t = elapsed_secs - delay_secs;
    if t <= 0. {
        return 0.;
    }
    let (omega, zeta) = spring.params();
    if zeta >= 0.999 {
        let decay = (-omega * t).exp();
        if decay * (1. + omega * t) < 0.0015 {
            return 1.;
        }
        return 1. - (1. + omega * t) * decay;
    }
    let decay = (-zeta * omega * t).exp();
    if decay < 0.0015 {
        return 1.;
    }
    let wd = omega * (1. - zeta * zeta).sqrt();
    let phase = wd * t;
    1. - decay * (phase.cos() + (zeta * omega / wd) * phase.sin())
}

/// Pre-evaluate [`wave_spring`] across `N` evenly spaced normalized delays in `0.0..=1.0`
/// once per frame so large canvases sample wave progress via cheap linear interpolation.
#[must_use]
pub fn wave_spring_lut<const N: usize>(
    elapsed_secs: f32,
    max_delay_secs: f32,
    spring: Spring,
) -> [f32; N] {
    let mut lut = [0.0_f32; N];
    let denom = (N.saturating_sub(1)).max(1) as f32;
    for (i, slot) in lut.iter_mut().enumerate() {
        let norm = i as f32 / denom;
        *slot = wave_spring(elapsed_secs, norm * max_delay_secs, spring);
    }
    lut
}

/// Sample a pre-evaluated wave LUT produced by [`wave_spring_lut`] at normalized delay `0.0..=1.0`.
#[must_use]
pub fn sample_lut<const N: usize>(lut: &[f32; N], norm_delay: f32) -> f32 {
    if N == 0 {
        return 1.0;
    }
    if N == 1 {
        return lut[0];
    }
    let scaled = norm_delay.clamp(0.0, 1.0) * (N - 1) as f32;
    let lo = (scaled.floor() as usize).min(N - 1);
    let hi = (lo + 1).min(N - 1);
    let frac = scaled - lo as f32;
    lut[lo] + (lut[hi] - lut[lo]) * frac
}

/// Returns `true` when every item up to `max_delay_secs` has settled cleanly at `1.0`.
#[must_use]
pub fn wave_spring_settled(elapsed_secs: f32, max_delay_secs: f32, spring: Spring) -> bool {
    let t = elapsed_secs - max_delay_secs;
    if t <= 0. {
        return false;
    }
    let (omega, zeta) = spring.params();
    if zeta >= 0.999 {
        (-omega * t).exp() * (1. + omega * t) < 0.0015
    } else {
        (-zeta * omega * t).exp() < 0.0015
    }
}

/// Closed-form eased progress (`0.0 -> 1.0`) starting at `delay_secs` over `duration_secs`.
#[must_use]
pub fn wave_ease(elapsed_secs: f32, delay_secs: f32, duration_secs: f32, easing: Easing) -> f32 {
    if duration_secs <= 0. {
        return if elapsed_secs >= delay_secs { 1. } else { 0. };
    }
    let t = (elapsed_secs - delay_secs) / duration_secs;
    if t <= 0. {
        0.
    } else if t >= 1. {
        1.
    } else {
        easing.at(t)
    }
}
