use super::spring::{Spring, SpringState};
use super::{now, request_repaint_if_visible};
use crate::tokens::look;
use egui::{Context, Id, Rect};

/// Animated entry emitted by [`KeyedFade::step`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KeyedFadeSample {
    pub key: u64,
    pub rect: Rect,
    /// Raw spring value (may gently overshoot `1.0` when entering with an underdamped spring).
    pub raw: f32,
    /// Clamped opacity in `0.0..=1.0`.
    pub alpha: f32,
    pub active: bool,
}

#[derive(Clone, Copy)]
struct KeyedFadeEntry {
    key: u64,
    rect: Rect,
    spring: SpringState,
    active: bool,
}

#[derive(Clone, Default)]
struct KeyedFadeStore {
    entries: Vec<KeyedFadeEntry>,
    initialized: bool,
}

impl KeyedFadeStore {
    fn snap_to(&mut self, active: Option<(u64, Rect)>, time: f64) -> Vec<KeyedFadeSample> {
        self.initialized = true;
        self.entries.clear();
        let Some((key, rect)) = active else {
            return Vec::new();
        };
        self.entries.push(KeyedFadeEntry {
            key,
            rect,
            spring: SpringState {
                value: 1.,
                velocity: 0.,
                target: 1.,
                last_time: time,
            },
            active: true,
        });
        vec![KeyedFadeSample {
            key,
            rect,
            raw: 1.,
            alpha: 1.,
            active: true,
        }]
    }

    fn sync_active(&mut self, active: Option<(u64, Rect)>, time: f64, eps: f64) {
        let active_key = active.map(|(k, _)| k);
        let mut found = false;
        for e in &mut self.entries {
            let want_active = Some(e.key) == active_key;
            if want_active {
                found = true;
                if let Some((_, rect)) = active {
                    e.rect = rect;
                }
            }
            if e.active != want_active {
                e.active = want_active;
                let was_settled =
                    (e.spring.value - e.spring.target).abs() <= eps && e.spring.velocity == 0.;
                if was_settled {
                    e.spring.last_time = e.spring.last_time.max(time - (1.0 / 60.0));
                    e.spring.velocity = if want_active { 6.0 } else { -3.5 };
                }
                e.spring.target = f64::from(u8::from(want_active));
            }
        }
        if !found && let Some((key, rect)) = active {
            self.entries.push(KeyedFadeEntry {
                key,
                rect,
                spring: SpringState {
                    value: 0.,
                    velocity: 6.0,
                    target: 1.,
                    last_time: time - (1.0 / 60.0),
                },
                active: true,
            });
        }
    }

    fn advance_and_collect(
        &mut self,
        time: f64,
        l: crate::tokens::Look,
        enter: Spring,
        exit: Spring,
        eps: f64,
    ) -> (Vec<KeyedFadeSample>, bool) {
        const MAX_ENTRIES: usize = 8;
        let mut animating = false;
        for e in &mut self.entries {
            let spring = if e.active { enter } else { exit };
            if !e.spring.step(time, l, spring, eps) {
                animating = true;
            }
        }
        self.entries.retain(|e| e.active || e.spring.value > 0.002);
        while self.entries.len() > MAX_ENTRIES {
            let Some(drop_idx) = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.active)
                .min_by(|(_, a), (_, b)| a.spring.value.total_cmp(&b.spring.value))
                .map(|(idx, _)| idx)
            else {
                break;
            };
            self.entries.remove(drop_idx);
        }
        // Departing entries first, active entry last so the active selection always paints on top.
        let mut samples = Vec::with_capacity(self.entries.len());
        for pass_active in [false, true] {
            for e in &self.entries {
                if e.active == pass_active {
                    let raw = e.spring.value as f32;
                    let alpha = raw.clamp(0., 1.);
                    if e.active || alpha > 0.002 {
                        samples.push(KeyedFadeSample {
                            key: e.key,
                            rect: e.rect,
                            raw,
                            alpha,
                            active: e.active,
                        });
                    }
                }
            }
        }
        (samples, animating)
    }
}

/// Bounded per-key enter/exit animator for anchored highlights (such as Treemap single selection).
///
/// Tracks the active `(key, rect)` alongside up to 7 departing keys so `A -> B`, `A -> None`,
/// `None -> A`, and rapid mid-flight reversals all animate smoothly without snapping.
pub struct KeyedFade;

impl KeyedFade {
    #[must_use]
    pub fn step(
        ctx: &Context,
        id: Id,
        active: Option<(u64, Rect)>,
        animate: bool,
        enter: Spring,
        exit: Spring,
    ) -> Vec<KeyedFadeSample> {
        const EPS: f64 = 0.002;
        let l = look(ctx);
        let time = now(ctx);
        let key_slot = id.with("keyed-fade");
        let effective_animate = animate && !l.reduce_motion && l.motion.lists.selection_glide;

        let (samples, animating) = ctx.data_mut(|d| {
            let store = d.get_temp_mut_or_default::<KeyedFadeStore>(key_slot);
            if !effective_animate || !store.initialized {
                return (store.snap_to(active, time), false);
            }
            store.sync_active(active, time, EPS);
            store.advance_and_collect(time, l, enter, exit, EPS)
        });

        if animating {
            request_repaint_if_visible(ctx);
        }
        samples
    }

    pub fn forget(ctx: &Context, id: Id) {
        ctx.data_mut(|d| d.remove::<KeyedFadeStore>(id.with("keyed-fade")));
    }
}
