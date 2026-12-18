use super::spring::{Spring, SpringState};
use super::tracks::ScalarTrack;
use super::{DurationPreset, Easing, fade_blur_radius, now, request_repaint_after_if_visible};
use crate::tokens::look;
use egui::{Context, Id};

#[derive(Clone, Copy, Debug)]
pub struct PresenceFrame {
    pub progress: f32,
    pub opacity: f32,
    pub scale: f32,
    pub slide_y: f32,
    pub blur_radius: f32,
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

    fn settled(visible: bool, scale_from: f32, slide_px: f32) -> Self {
        let p = f32::from(visible);
        Self {
            progress: p,
            opacity: p,
            scale: if visible { 1. } else { scale_from },
            slide_y: if visible { 0. } else { slide_px },
            blur_radius: 0.,
            alive: visible,
        }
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
        request_repaint_after_if_visible(ctx, std::time::Duration::from_secs_f64(remaining));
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
            blur_radius: 0.,
            alive: true,
        }
    }

    #[must_use]
    pub fn item_enter(ctx: &Context, id: Id, is_new: bool, slide_px: f32) -> PresenceFrame {
        let l = look(ctx);
        if !is_new || l.reduce_motion || !l.motion.lists.selection_glide {
            return PresenceFrame::settled(true, 1., 0.);
        }
        Self::appear(ctx, id, true, Spring::Smooth, slide_px)
    }

    pub fn forget(ctx: &Context, id: Id) {
        ScalarTrack::forget(ctx, id);
    }

    /// Configurable scale-and-fade spring presence (default 95% -> 100%, adjustable in Motion settings).
    #[must_use]
    pub fn appear(
        ctx: &Context,
        id: Id,
        visible: bool,
        spring: Spring,
        slide_px: f32,
    ) -> PresenceFrame {
        Self::appear_if(ctx, id, visible, spring, slide_px, true)
    }

    /// Overlay/modal/toast/popover presence gated by `Look::motion.overlays.overlays`.
    #[must_use]
    pub fn overlay(
        ctx: &Context,
        id: Id,
        visible: bool,
        spring: Spring,
        slide_px: f32,
    ) -> PresenceFrame {
        let enabled = look(ctx).motion.overlays.overlays;
        Self::appear_if(ctx, id, visible, spring, slide_px, enabled)
    }

    /// Expand/collapse reveal presence gated by `Look::motion.pages.reveals`.
    #[must_use]
    pub fn reveal(
        ctx: &Context,
        id: Id,
        visible: bool,
        spring: Spring,
        slide_px: f32,
    ) -> PresenceFrame {
        let enabled = look(ctx).motion.pages.reveals;
        Self::appear_if(ctx, id, visible, spring, slide_px, enabled)
    }

    /// Keep the settled endpoint when a layout first appears or tracks a live resize.
    #[must_use]
    pub(crate) fn section(ctx: &Context, id: Id, visible: bool, animate: bool) -> PresenceFrame {
        let l = look(ctx);
        if animate && l.motion.pages.reveals && !l.reduce_motion {
            return Self::reveal(ctx, id, visible, Spring::ListSelection, 6.);
        }
        if !visible {
            ScalarTrack::clear_spring(ctx, id);
            return PresenceFrame::settled(false, 1., 0.);
        }
        let (progress, _) =
            ScalarTrack::spring_tracked_if(ctx, id, 1., 1., Spring::ListSelection, false);
        PresenceFrame {
            progress,
            ..PresenceFrame::settled(true, 1., 0.)
        }
    }

    fn appear_if(
        ctx: &Context,
        id: Id,
        visible: bool,
        spring: Spring,
        slide_px: f32,
        category_enabled: bool,
    ) -> PresenceFrame {
        let l = look(ctx);
        let base = l.enter_scale.clamp(
            *crate::tokens::ENTER_SCALE.start(),
            *crate::tokens::ENTER_SCALE.end(),
        );
        let slide = slide_px * l.motion.overlays.slide_distance;
        if !category_enabled {
            ctx.data_mut(|d| d.remove::<SpringState>(id));
            return PresenceFrame::settled(visible, base, slide);
        }
        if !visible && ctx.data(|d| d.get_temp::<SpringState>(id).is_none()) {
            return PresenceFrame::settled(false, base, slide);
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
            scale: base + (1.0 - base) * raw,
            slide_y: slide * (1. - raw),
            blur_radius: if visible {
                0.
            } else {
                fade_blur_radius(l, clamped)
            },
            alive,
        }
    }

    #[must_use]
    pub fn hover_reveal(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        let enabled = look(ctx).motion.lists.hover_transitions;
        Self::appear_if(ctx, id, visible, Spring::Snappy, 5., enabled)
    }

    /// Inline success messages expire once per action, even on an otherwise idle page.
    #[must_use]
    pub fn feedback_expired(ctx: &Context, id: Id, action: Option<u64>) -> bool {
        Self::dwell(ctx, id, action, 3.0).is_some()
    }

    #[must_use]
    pub fn tooltip(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        Self::overlay(ctx, id, visible, Spring::Snappy, 4.)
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
            request_repaint_after_if_visible(
                ctx,
                std::time::Duration::from_secs_f64((delay_seconds - elapsed).max(0.016)),
            );
            None
        }
    }

    /// Constant-energy (`enter_opacity + depart_opacity == 1.0`) arrival transition pairing
    /// silky `EaseOutQuint` spatial glide with razor-sharp focus (no blur on fade-in).
    #[must_use]
    pub fn crossfade_enter(
        ctx: &Context,
        id: Id,
        duration: DurationPreset,
        slide_px: f32,
    ) -> PresenceFrame {
        let u = ScalarTrack::sample_from(ctx, id, 0., 1., duration, Easing::Linear);
        if u >= 1. {
            ctx.data_mut(|d| d.remove::<ScalarTrack>(id));
        }
        Self::enter_at(u, slide_px)
    }

    pub(super) fn enter_at(u: f32, slide_px: f32) -> PresenceFrame {
        let slide_t = Easing::EaseOutQuint.at(u);
        let rem = (1. - u).max(0.);
        let opacity = (1. - rem * rem).clamp(0., 1.);
        PresenceFrame {
            progress: u,
            opacity,
            scale: 1.,
            slide_y: slide_px * (1. - slide_t),
            blur_radius: 0.,
            alive: true,
        }
    }

    /// Constant-energy departure counterpart to [`Self::crossfade_enter`]: begins softening into
    /// optical Gaussian blur immediately as the departing page or workspace glides away.
    #[must_use]
    pub fn crossfade_depart(
        ctx: &Context,
        id: Id,
        duration: DurationPreset,
        scale_from: f32,
        slide_px: f32,
    ) -> PresenceFrame {
        let u = ScalarTrack::sample_from(ctx, id, 0., 1., duration, Easing::Linear);
        let frame = Self::depart_at(ctx, u, scale_from, slide_px);
        if !frame.alive {
            ctx.data_mut(|d| d.remove::<ScalarTrack>(id));
        }
        frame
    }

    pub(super) fn depart_at(
        ctx: &Context,
        u: f32,
        scale_from: f32,
        slide_px: f32,
    ) -> PresenceFrame {
        let l = look(ctx);
        let rem = (1. - u).max(0.);
        let opacity = (rem * rem).clamp(0., 1.);
        let alive = u < 0.999 && opacity > 0.001;
        let slide_t = Easing::EaseOutCubic.at(u);
        PresenceFrame {
            progress: 1. - u,
            opacity,
            scale: egui::lerp(1.0..=scale_from, slide_t),
            slide_y: slide_px * slide_t,
            blur_radius: fade_blur_radius(l, opacity),
            alive,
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
        let l = look(ctx);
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
            blur_radius: fade_blur_radius(l, progress),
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
        let l = look(ctx);
        if !visible && ctx.data(|d| d.get_temp::<ScalarTrack>(id).is_none()) {
            return PresenceFrame::settled(false, scale_from, slide_px);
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
            blur_radius: if visible {
                0.
            } else {
                fade_blur_radius(l, progress)
            },
            alive,
        }
    }
}
