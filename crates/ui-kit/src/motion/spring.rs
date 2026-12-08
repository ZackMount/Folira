#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spring {
    /// Tactile responsive spring for tooltips, hover controls, and selection indicators.
    Snappy,
    /// Smooth organic spring for thumbs, modals, toasts, and QR reveals.
    Smooth,
    /// Critically damped spring (zero overshoot) for scroll-to-target and window height.
    Scroll,
    /// Critically damped spring (zero overshoot) for tile layout and keyboard split resizes.
    Layout,
    /// Fast critically damped spring (zero overshoot) for list row selection glide.
    ListSelection,
    /// Restrained cushion spring (~1.1% overshoot) for subtle mutual-packing block settles.
    Bouncy,
    /// Whisper-soft settle spring (~0.5% overshoot) for spatial folder transitions and reflows.
    BouncySoft,
}

impl Spring {
    pub(super) fn params(self) -> (f32, f32) {
        match self {
            Self::Snappy => (24., 0.90),
            Self::Smooth => (17., 0.92),
            Self::Scroll => (16., 1.0),
            Self::Layout => (19., 1.0),
            Self::ListSelection => (28., 1.0),
            Self::Bouncy => (22., 0.77),
            Self::BouncySoft => (19., 0.80),
        }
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
    pub(super) fn step(&mut self, time: f64, speed: f32, spring: Spring, eps: f64) -> bool {
        // Closed-form analytical oscillator is unconditionally stable for any dt >= 0.
        let dt = (time - self.last_time).max(0.) * f64::from(speed);
        self.last_time = time;
        let (omega, zeta) = spring.params();
        let (omega, zeta) = (f64::from(omega), f64::from(zeta));
        if dt <= 0. {
            return (self.value - self.target).abs() <= eps
                && self.velocity.abs() <= eps * omega.max(10.);
        }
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
