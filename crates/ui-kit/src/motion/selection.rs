use super::spring::SpringState;
use super::{now, request_repaint_if_visible};
use crate::tokens::look;
use egui::{Context, Id};

/// Animated enter/exit sample for a single item inside a multi-selection (list row or treemap
/// block), returned by [`SelectionPresence::sample`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SelectionPresenceSample {
    /// Current animated presence in `0.0..=1.0`.
    pub progress: f32,
    /// `true` while currently selected (entering or settled); `false` while fading out.
    pub entering: bool,
}

impl SelectionPresenceSample {
    pub const INACTIVE: Self = Self {
        progress: 0.,
        entering: false,
    };

    #[must_use]
    pub fn visible(self) -> bool {
        self.progress > 0.002
    }
}

/// Hand-off hint published by [`SelectionPresence::begin`] when a list enters single-selection
/// mode, consumed by `list_backdrop` so multi-to-single and empty-to-single clicks animate cleanly.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SingleHandoff {
    /// Staying in single-selection mode (normal A -> B glide).
    #[default]
    Continuing,
    /// Entered single-selection on a row that was not previously selected (smooth bloom-in).
    FreshEnter,
    /// Collapsed multi-selection onto a row that was already selected (tactile focus lock-in).
    FocusLock,
}

#[derive(Clone, Copy)]
struct PresenceItem {
    spring: SpringState,
    last_epoch: u64,
}

impl PresenceItem {
    fn settled(value: f64, time: f64, epoch: u64) -> Self {
        Self {
            spring: SpringState {
                value,
                velocity: 0.,
                target: value,
                last_time: time,
            },
            last_epoch: epoch,
        }
    }

    fn value(&self) -> f32 {
        (self.spring.value as f32).clamp(0., 1.)
    }

    fn step_toward(
        &mut self,
        want: f64,
        time: f64,
        speed: f32,
        stiffness: f32,
        reduce_motion: bool,
    ) -> bool {
        if reduce_motion {
            self.spring.value = want;
            self.spring.velocity = 0.;
            self.spring.target = want;
            self.spring.last_time = time;
            return true;
        }
        let omega =
            if want > 0.5 { 22.0_f64 } else { 18.0_f64 } * f64::from(stiffness.clamp(0.5, 2.0));
        let target_changed = (self.spring.target - want).abs() > 0.5;
        if target_changed {
            self.spring.target = want;
            // Give a gentle directional velocity kick + half-frame lead when starting from rest
            // so both enter and exit begin visibly on frame 1 with zero perceived lag.
            if self.spring.velocity.abs() < 0.25 {
                let dir = if want > self.spring.value { 1.0 } else { -1.0 };
                self.spring.velocity = dir * omega * if want > 0.5 { 0.45 } else { 0.35 };
                self.spring.last_time = time - (1.0 / 120.0);
            } else {
                self.spring.last_time = self.spring.last_time.max(time - (1.0 / 60.0));
            }
        }
        // Critically damped (zeta = 1.0, zero overshoot): snappy ~170ms enter, smooth ~210ms exit.
        let dt = (time - self.spring.last_time).max(0.) * f64::from(speed);
        self.spring.last_time = time;
        if dt > 0. {
            let disp = self.spring.value - want;
            let decay = (-omega * dt).exp();
            let b = self.spring.velocity + omega * disp;
            self.spring.value = want + (disp + b * dt) * decay;
            self.spring.velocity = (self.spring.velocity - b * omega * dt) * decay;
        }
        let eps = 0.003_f64;
        if (self.spring.value - want).abs() <= eps && self.spring.velocity.abs() <= eps * omega {
            self.spring.value = want;
            self.spring.velocity = 0.;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Default)]
struct SelectionPresenceStore {
    epoch: u64,
    last_rev: Option<u64>,
    last_single: Option<u64>,
    items: std::collections::HashMap<u64, PresenceItem>,
}

/// Bounded per-container enter/exit animator for multi-selection (virtualized lists and treemaps).
///
/// Tracks only items visible in the current frame (`O(visible)` memory even on multi-million-row
/// tables), suppresses fake pop-ins during plain scrolling when `selection_rev` did not change,
/// and seamlessly hands off to/from a single-row gliding indicator via `single_primary`.
pub struct SelectionPresence {
    ctx: Context,
    id: Id,
    time: f64,
    speed: f32,
    stiffness: f32,
    reduce_motion: bool,
    rev_changed: bool,
    animating: bool,
    store: SelectionPresenceStore,
}

impl SelectionPresence {
    #[must_use]
    pub fn begin(ctx: &Context, id: Id, selection_rev: u64, single_primary: Option<u64>) -> Self {
        let key = id.with("sel-presence");
        let handoff_key = id.with("sel-handoff");
        let time = now(ctx);
        let l = look(ctx);
        let mut store = ctx
            .data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<SelectionPresenceStore>(key)));
        store.epoch = store.epoch.wrapping_add(1);
        let rev_changed = store.last_rev.is_some_and(|prev| prev != selection_rev);
        store.last_rev = Some(selection_rev);

        // Leaving single-selection mode (into multi-select/marquee or empty): seed the outgoing
        // single item at 1.0 so it either stays rock-solid (if kept) or fades out cleanly.
        if let Some(prev) = store.last_single
            && single_primary.is_none()
        {
            store
                .items
                .entry(prev)
                .or_insert_with(|| PresenceItem::settled(1., time, store.epoch));
        }

        // Entering or staying in single-selection mode: hand off cleanly to `list_backdrop` while
        // keeping all departed multi-selection siblings in `store.items` to fade out smoothly.
        let handoff = if let Some(cur) = single_primary {
            let was_in_multi = store
                .items
                .remove(&cur)
                .is_some_and(|item| item.value() > 0.5);
            if store.last_single.is_some() {
                SingleHandoff::Continuing
            } else if was_in_multi {
                SingleHandoff::FocusLock
            } else if rev_changed {
                SingleHandoff::FreshEnter
            } else {
                SingleHandoff::Continuing
            }
        } else {
            SingleHandoff::Continuing
        };
        ctx.data_mut(|d| {
            if single_primary.is_some() {
                d.insert_temp(handoff_key, handoff);
            } else {
                d.remove::<SingleHandoff>(handoff_key);
            }
        });
        store.last_single = single_primary;

        Self {
            ctx: ctx.clone(),
            id: key,
            time,
            speed: l.motion_speed,
            stiffness: l.motion.spring_stiffness,
            reduce_motion: l.reduce_motion || !l.motion.lists.selection_glide,
            rev_changed,
            animating: false,
            store,
        }
    }

    #[must_use]
    pub fn take_single_handoff(ctx: &Context, id: Id) -> SingleHandoff {
        ctx.data_mut(|d| d.remove_temp::<SingleHandoff>(id.with("sel-handoff")))
            .unwrap_or(SingleHandoff::Continuing)
    }

    #[must_use]
    pub fn sample(&mut self, item_key: u64, selected: bool) -> SelectionPresenceSample {
        let epoch = self.store.epoch;
        let want = f64::from(u8::from(selected));
        if let Some(item) = self.store.items.get_mut(&item_key) {
            item.last_epoch = epoch;
            let settled = item.step_toward(
                want,
                self.time,
                self.speed,
                self.stiffness,
                self.reduce_motion,
            );
            if !settled {
                self.animating = true;
            }
            return SelectionPresenceSample {
                progress: item.value(),
                entering: selected,
            };
        }
        if !selected {
            return SelectionPresenceSample::INACTIVE;
        }
        if self.rev_changed && !self.reduce_motion {
            let mut item = PresenceItem::settled(0., self.time, epoch);
            let settled = item.step_toward(1., self.time, self.speed, self.stiffness, false);
            let val = item.value();
            self.store.items.insert(item_key, item);
            if !settled {
                self.animating = true;
            }
            SelectionPresenceSample {
                progress: val,
                entering: true,
            }
        } else {
            self.store
                .items
                .insert(item_key, PresenceItem::settled(1., self.time, epoch));
            SelectionPresenceSample {
                progress: 1.,
                entering: true,
            }
        }
    }

    pub fn finish(mut self) {
        let epoch = self.store.epoch;
        self.store.items.retain(|_, item| {
            item.last_epoch == epoch && (item.spring.target > 0.5 || item.value() > 0.002)
        });
        if self.animating {
            request_repaint_if_visible(&self.ctx);
        }
        self.ctx.data_mut(|d| d.insert_temp(self.id, self.store));
    }

    pub fn forget(ctx: &Context, id: Id) {
        ctx.data_mut(|d| {
            d.remove::<SelectionPresenceStore>(id.with("sel-presence"));
            d.remove::<SingleHandoff>(id.with("sel-handoff"));
        });
    }
}
