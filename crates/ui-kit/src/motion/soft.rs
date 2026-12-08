use super::now;
use super::spring::{Spring, oscillate};
use crate::tokens::look;
use egui::{Context, Id};

/// Longest step a soft-body simulation advances in one frame. A stalled frame slows the
/// motion down instead of teleporting thousands of cells to their rest positions.
const MAX_STEP: f64 = 1.0 / 30.0;

/// Velocity-carrying scalar for canvases that integrate thousands of springs per frame
/// (one per cell edge). Retargeting mid-flight keeps velocity, so interrupted motion
/// never jumps.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SoftScalar {
    pub value: f32,
    pub velocity: f32,
}

impl SoftScalar {
    #[must_use]
    pub const fn at(value: f32) -> Self {
        Self {
            value,
            velocity: 0.,
        }
    }

    /// Advance toward `target` by `dt` scaled seconds. Snaps exactly onto `target` and
    /// returns `true` once displacement and velocity both fall within `eps`.
    pub fn step(&mut self, target: f32, dt: f32, spring: Spring, eps: f32) -> bool {
        self.step_with(target, dt, spring, eps, crate::tokens::Look::default())
    }

    /// Advance toward `target` by `dt` scaled seconds with user-tuned spring stiffness and bounce.
    pub fn step_with(
        &mut self,
        target: f32,
        dt: f32,
        spring: Spring,
        eps: f32,
        l: crate::tokens::Look,
    ) -> bool {
        let disp = self.value - target;
        if disp == 0. && self.velocity == 0. {
            return true;
        }
        let (omega, zeta) = spring.params_for(l);
        if dt > 0. {
            let (new_disp, vel) = oscillate(
                f64::from(disp),
                f64::from(self.velocity),
                f64::from(dt),
                f64::from(omega),
                f64::from(zeta),
            );
            self.value = target + new_disp as f32;
            self.velocity = vel as f32;
        }
        let settled = (self.value - target).abs() <= eps && self.velocity.abs() <= eps * omega;
        if settled {
            *self = Self::at(target);
        }
        settled
    }

    /// Oscillation envelope around `target`: unlike raw displacement or speed it never
    /// pulses through zero at turning points, so styling driven by it decays smoothly.
    #[must_use]
    pub fn amplitude(self, target: f32, spring: Spring) -> f32 {
        let (omega, _) = spring.params();
        (self.value - target).hypot(self.velocity / omega)
    }
}

/// Per-canvas frame clock for soft-body simulations.
pub struct SoftClock;

impl SoftClock {
    /// Scaled seconds since this clock's previous tick (capped to one 30 Hz frame), or
    /// `None` while reduced motion is enabled.
    #[must_use]
    pub fn tick(ctx: &Context, id: Id) -> Option<f32> {
        let l = look(ctx);
        let time = now(ctx);
        let prev = ctx.data_mut(|d| {
            let prev = d.get_temp::<SoftTick>(id);
            d.insert_temp(id, SoftTick(time));
            prev
        });
        if l.reduce_motion {
            return None;
        }
        let dt = prev.map_or(1.0 / 60.0, |p| (time - p.0).clamp(0., MAX_STEP));
        Some((dt * f64::from(l.motion_speed)) as f32)
    }
}

#[derive(Clone, Copy)]
struct SoftTick(f64);
