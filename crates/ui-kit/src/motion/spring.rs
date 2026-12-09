use crate::tokens::Look;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spring {
    /// Tactile responsive spring for tooltips, hover controls, and selection indicators.
    Snappy,
    /// Smooth organic spring for thumbs, modals, toasts, and QR reveals.
    Smooth,
    /// Critically damped spring (zero overshoot) for scroll-to-target and window height.
    Scroll,
    /// Gentle critically damped spring (zero overshoot) for elastic viewport edge bounce-back.
    Boundary,
    /// Critically damped spring (zero overshoot) for tile layout and keyboard split resizes.
    Layout,
    /// Fast critically damped spring (zero overshoot) for list row selection glide.
    ListSelection,
    /// Restrained cushion spring (~1.1% overshoot) for subtle mutual-packing block settles.
    Bouncy,
    /// Whisper-soft settle spring (~0.5% overshoot) for spatial folder transitions and reflows.
    BouncySoft,
    /// Soft-body cell spring (~2% overshoot): packed cells squeeze and settle with a
    /// restrained rebound. Shared edges use the same spring so a tiling stays watertight.
    Jelly,
    /// Bubble pop spring (~4% overshoot) for cells inflating into or bursting out of a packing.
    Pop,
}

impl Spring {
    pub(super) fn params(self) -> (f32, f32) {
        match self {
            Self::Snappy => (24., 0.90),
            Self::Smooth => (17., 0.92),
            Self::Scroll => (16., 1.0),
            Self::Boundary => (10.5, 1.0),
            Self::Layout => (19., 1.0),
            Self::ListSelection => (28., 1.0),
            Self::Bouncy => (22., 0.77),
            Self::BouncySoft => (19., 0.80),
            Self::Jelly => (15., 0.78),
            Self::Pop => (17., 0.72),
        }
    }

    /// Resolve `(omega, zeta)` modulated by user-configured spring stiffness and bounce.
    /// At default (`stiffness = 1.0`, `bounce = 0.35`), returns the exact base parameters.
    pub(super) fn params_for(self, l: Look) -> (f32, f32) {
        let (base_omega, base_zeta) = self.params();
        let omega = base_omega * l.motion.spring_stiffness.clamp(0.5, 2.0);
        if base_zeta >= 0.999 {
            return (omega, 1.0);
        }
        let bounce = l.motion.spring_bounce.clamp(0.0, 1.0);
        let zeta = if bounce <= 0.35 {
            let t = bounce / 0.35;
            1.0 + (base_zeta - 1.0) * t
        } else {
            let t = (bounce - 0.35) / 0.65;
            let low = (base_zeta * 0.62).max(0.45);
            base_zeta + (low - base_zeta) * t
        };
        (omega, zeta)
    }
}

#[derive(Clone, Copy)]
pub(super) struct SpringState {
    // Use f64 so multi-million-row content coordinates (~1e8 px) never lose sub-pixel precision.
    pub(super) value: f64,
    pub(super) velocity: f64,
    pub(super) target: f64,
    pub(super) last_time: f64,
}

impl SpringState {
    pub(super) fn step(&mut self, time: f64, l: Look, spring: Spring, eps: f64) -> bool {
        // Closed-form analytical oscillator is unconditionally stable for any dt >= 0.
        let dt = (time - self.last_time).max(0.) * f64::from(l.motion_speed);
        self.last_time = time;
        let (omega, zeta) = spring.params_for(l);
        let (omega, zeta) = (f64::from(omega), f64::from(zeta));
        if dt <= 0. {
            return (self.value - self.target).abs() <= eps
                && self.velocity.abs() <= eps * omega.max(10.);
        }
        let (disp, vel) = oscillate(self.value - self.target, self.velocity, dt, omega, zeta);
        self.value = self.target + disp;
        self.velocity = vel;
        if (self.value - self.target).abs() <= eps && self.velocity.abs() <= eps * omega {
            self.value = self.target;
            self.velocity = 0.;
            true
        } else {
            false
        }
    }
}

/// Closed-form damped oscillator: advances `(displacement, velocity)` by `dt` seconds.
/// Unconditionally stable for any `dt >= 0`.
pub(super) fn oscillate(disp: f64, vel: f64, dt: f64, omega: f64, zeta: f64) -> (f64, f64) {
    if zeta >= 0.999 {
        let decay = (-omega * dt).exp();
        let b = vel + omega * disp;
        ((disp + b * dt) * decay, (vel - b * omega * dt) * decay)
    } else {
        let wd = omega * (1. - zeta * zeta).sqrt();
        let decay = (-zeta * omega * dt).exp();
        let (sin, cos) = (wd * dt).sin_cos();
        let b = (vel + zeta * omega * disp) / wd;
        (
            decay * (disp * cos + b * sin),
            decay * ((b * wd - disp * zeta * omega) * cos - (disp * wd + b * zeta * omega) * sin),
        )
    }
}
