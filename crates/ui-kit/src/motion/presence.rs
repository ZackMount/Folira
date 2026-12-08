use super::spring::{Spring, SpringState};
use super::tracks::ScalarTrack;
use super::{DurationPreset, Easing, now, request_repaint_after_if_visible};
use crate::tokens::look;
use egui::{Context, Id};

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
        let base = look(ctx).enter_scale.clamp(
            *crate::tokens::ENTER_SCALE.start(),
            *crate::tokens::ENTER_SCALE.end(),
        );
        if !visible && ctx.data(|d| d.get_temp::<SpringState>(id).is_none()) {
            return PresenceFrame {
                progress: 0.,
                opacity: 0.,
                scale: base,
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
            scale: base + (1.0 - base) * raw,
            slide_y: slide_px * (1. - raw),
            alive,
        }
    }

    #[must_use]
    pub fn hover_reveal(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        Self::appear(ctx, id, visible, Spring::Snappy, 5.)
    }

    #[must_use]
    pub fn tooltip(ctx: &Context, id: Id, visible: bool) -> PresenceFrame {
        Self::appear(ctx, id, visible, Spring::Snappy, 4.)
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
