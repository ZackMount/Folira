use serde::{Deserialize, Serialize};
use std::ops::RangeInclusive;

pub const SPRING_STIFFNESS: RangeInclusive<f32> = 0.50..=2.00;
pub const SPRING_BOUNCE: RangeInclusive<f32> = 0.00..=1.00;
pub const FADE_BLUR_RADIUS: RangeInclusive<f32> = 2.0..=24.0;
pub const FADE_BLUR_CURVE: RangeInclusive<f32> = 0.60..=2.50;
pub const SLIDE_DISTANCE: RangeInclusive<f32> = 0.00..=2.00;
pub const TOOLTIP_DELAY: RangeInclusive<f32> = 0.00..=1.00;
pub const PAGE_TRAVEL: RangeInclusive<f32> = 0.00..=2.00;
pub const TREEMAP_STAGGER: RangeInclusive<f32> = 0.00..=2.00;

const fn default_true() -> bool {
    true
}
const fn default_one() -> f32 {
    1.0
}
const fn default_spring_bounce() -> f32 {
    0.35
}
const fn default_fade_blur_radius() -> f32 {
    12.0
}
const fn default_fade_blur_curve() -> f32 {
    0.85
}
const fn default_tooltip_delay() -> f32 {
    0.45
}

fn clamp_or(value: &mut f32, range: RangeInclusive<f32>, fallback: f32) {
    *value = if value.is_finite() {
        value.clamp(*range.start(), *range.end())
    } else {
        fallback
    };
}

/// Unified Metal GPU optical blur synchronized with fade-in/fade-out transitions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FadeBlurSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Peak Gaussian blur radius in logical points at zero opacity (`2.0 ..= 24.0 pt`).
    #[serde(default = "default_fade_blur_radius")]
    pub radius: f32,
    /// Focus snap curve exponent (`(1 - opacity).powf(curve)`): higher snaps sharper faster.
    #[serde(default = "default_fade_blur_curve")]
    pub curve: f32,
}

impl Default for FadeBlurSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            radius: default_fade_blur_radius(),
            curve: default_fade_blur_curve(),
        }
    }
}

/// Window, modal, drawer, toast, tooltip, and popover transition settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct OverlayMotionSettings {
    #[serde(default = "default_true")]
    pub windows: bool,
    #[serde(default = "default_true")]
    pub overlays: bool,
    /// Slide travel distance multiplier for overlays, reveals, and popovers (`0% ..= 200%`).
    #[serde(default = "default_one")]
    pub slide_distance: f32,
    /// Hover dwell delay before tooltips appear (`0.00 ..= 1.00 s`).
    #[serde(default = "default_tooltip_delay")]
    pub tooltip_delay: f32,
}

impl Default for OverlayMotionSettings {
    fn default() -> Self {
        Self {
            windows: true,
            overlays: true,
            slide_distance: default_one(),
            tooltip_delay: default_tooltip_delay(),
        }
    }
}

/// Directional page switch, workspace transition, and expand/collapse reveal settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PageMotionSettings {
    #[serde(default = "default_true")]
    pub page_transitions: bool,
    #[serde(default = "default_true")]
    pub reveals: bool,
    /// Travel distance multiplier for page and workspace slide transitions (`0% ..= 200%`).
    #[serde(default = "default_one")]
    pub page_travel: f32,
}

impl Default for PageMotionSettings {
    fn default() -> Self {
        Self {
            page_transitions: true,
            reveals: true,
            page_travel: default_one(),
        }
    }
}

/// List selection glide, keyboard smooth scroll, and hover/control micro-interaction settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ListMotionSettings {
    #[serde(default = "default_true")]
    pub selection_glide: bool,
    #[serde(default = "default_true")]
    pub smooth_scroll: bool,
    #[serde(default = "default_true")]
    pub hover_transitions: bool,
}

impl Default for ListMotionSettings {
    fn default() -> Self {
        Self {
            selection_glide: true,
            smooth_scroll: true,
            hover_transitions: true,
        }
    }
}

/// Treemap soft-body reflow, bubble pop, and camera zoom physics settings.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TreemapMotionSettings {
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// Ripple stagger spread multiplier for Treemap cell entrances (`0% ..= 200%`).
    #[serde(default = "default_one")]
    pub stagger: f32,
}

impl Default for TreemapMotionSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            stagger: default_one(),
        }
    }
}

/// Fine-grained per-category motion switches and physics parameters persisted in [`super::Look`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MotionSettings {
    /// Multiplier for spring natural frequency (`0.50 ..= 2.00`).
    #[serde(default = "default_one")]
    pub spring_stiffness: f32,
    /// Elasticity / overshoot amount for non-critical springs (`0.00 ..= 1.00`, default `0.35`).
    #[serde(default = "default_spring_bounce")]
    pub spring_bounce: f32,
    #[serde(default)]
    pub blur: FadeBlurSettings,
    #[serde(default)]
    pub overlays: OverlayMotionSettings,
    #[serde(default)]
    pub pages: PageMotionSettings,
    #[serde(default)]
    pub lists: ListMotionSettings,
    #[serde(default)]
    pub treemap: TreemapMotionSettings,
}

impl Default for MotionSettings {
    fn default() -> Self {
        Self {
            spring_stiffness: default_one(),
            spring_bounce: default_spring_bounce(),
            blur: FadeBlurSettings::default(),
            overlays: OverlayMotionSettings::default(),
            pages: PageMotionSettings::default(),
            lists: ListMotionSettings::default(),
            treemap: TreemapMotionSettings::default(),
        }
    }
}

impl MotionSettings {
    /// Clamp every numeric field into its valid range (replacing NaN/inf with defaults) so
    /// hand-edited settings files remain usable without rejecting the whole config.
    pub fn normalize(&mut self) {
        let def = Self::default();
        clamp_or(
            &mut self.spring_stiffness,
            SPRING_STIFFNESS,
            def.spring_stiffness,
        );
        clamp_or(&mut self.spring_bounce, SPRING_BOUNCE, def.spring_bounce);
        clamp_or(&mut self.blur.radius, FADE_BLUR_RADIUS, def.blur.radius);
        clamp_or(&mut self.blur.curve, FADE_BLUR_CURVE, def.blur.curve);
        clamp_or(
            &mut self.overlays.slide_distance,
            SLIDE_DISTANCE,
            def.overlays.slide_distance,
        );
        clamp_or(
            &mut self.overlays.tooltip_delay,
            TOOLTIP_DELAY,
            def.overlays.tooltip_delay,
        );
        clamp_or(
            &mut self.pages.page_travel,
            PAGE_TRAVEL,
            def.pages.page_travel,
        );
        clamp_or(
            &mut self.treemap.stagger,
            TREEMAP_STAGGER,
            def.treemap.stagger,
        );
    }

    #[must_use]
    pub fn approx_eq(self, other: Self) -> bool {
        self.blur.enabled == other.blur.enabled
            && self.overlays.windows == other.overlays.windows
            && self.overlays.overlays == other.overlays.overlays
            && self.pages.page_transitions == other.pages.page_transitions
            && self.pages.reveals == other.pages.reveals
            && self.lists == other.lists
            && self.treemap.enabled == other.treemap.enabled
            && (self.spring_stiffness - other.spring_stiffness).abs() < 1e-4
            && (self.spring_bounce - other.spring_bounce).abs() < 1e-4
            && (self.blur.radius - other.blur.radius).abs() < 1e-4
            && (self.blur.curve - other.blur.curve).abs() < 1e-4
            && (self.overlays.slide_distance - other.overlays.slide_distance).abs() < 1e-4
            && (self.overlays.tooltip_delay - other.overlays.tooltip_delay).abs() < 1e-4
            && (self.pages.page_travel - other.pages.page_travel).abs() < 1e-4
            && (self.treemap.stagger - other.treemap.stagger).abs() < 1e-4
    }
}
