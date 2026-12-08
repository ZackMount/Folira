use super::spring::{Spring, SpringState};
use super::tracks::{ListSelectionFrame, ScalarTrack};
use super::{now, request_repaint_if_visible};
use crate::tokens::look;
use egui::{Context, Id};

#[derive(Clone, Copy)]
struct ScrollSpring {
    state: SpringState,
    spring: Spring,
    /// When true, scroll offset is derived directly from the gliding selection pill (`glide_id`)
    /// instead of running a second competing spring, eliminating top/bottom edge jitter during
    /// fast keyboard holds.
    follow_selection: bool,
}

#[derive(Clone, Copy)]
pub(super) struct ListGlideState {
    spring: SpringState,
    /// Timestamp of the frame when `step_scroll_spring_synced` already stepped this glide so
    /// `glide_list_selection` returns the exact same coordinate without re-clamping or diverging.
    synced_time: f64,
    /// Exact screen-locked content Y (quantized to the active `ScrollArea` offset) when the pill
    /// is pinned to the top or bottom viewport edge while the list streams past.
    render_y: Option<f64>,
    /// True while pinned to a viewport edge so screen-space velocity is zero (no stretch wobble).
    edge_locked: bool,
}

impl ScalarTrack {
    /// Arm a critically-damped 0% -> 100% A->B scroll spring from `current` to `target`.
    pub fn start_scroll_spring(ctx: &Context, id: Id, current: f32, target: f32) {
        let l = look(ctx);
        let time = now(ctx);
        let start = if l.reduce_motion
            || !l.motion.lists.smooth_scroll
            || (target - current).abs() <= 0.5
        {
            target
        } else {
            current
        };
        ctx.data_mut(|d| {
            d.insert_temp(
                id,
                ScrollSpring {
                    state: SpringState {
                        value: f64::from(start),
                        velocity: 0.,
                        target: f64::from(target),
                        last_time: time,
                    },
                    spring: Spring::Scroll,
                    follow_selection: false,
                },
            );
        });
        ctx.request_repaint();
    }

    /// Advance an armed scroll spring. Returns `Some(offset)` while gliding (including
    /// the final arrival frame), then clears itself so manual scrolling resumes freely.
    #[must_use]
    pub fn step_scroll_spring(ctx: &Context, id: Id) -> Option<f32> {
        let mut entry = ctx.data(|d| d.get_temp::<ScrollSpring>(id))?;
        let l = look(ctx);
        if l.reduce_motion || !l.motion.lists.smooth_scroll {
            ctx.data_mut(|d| d.remove::<ScrollSpring>(id));
            return Some(entry.state.target as f32);
        }
        let settled = entry.state.step(now(ctx), l, entry.spring, 0.25);
        if settled {
            ctx.data_mut(|d| d.remove::<ScrollSpring>(id));
            Some(entry.state.target as f32)
        } else {
            ctx.data_mut(|d| d.insert_temp(id, entry));
            request_repaint_if_visible(ctx);
            Some(entry.state.value as f32)
        }
    }

    /// Advance an armed scroll spring while keeping the smoothly gliding list selection pill
    /// (`glide_id`) locked inside `[offset, offset + viewport]` on every frame — preserving full
    /// spring motion during fast arrow holds without ever letting the highlight drift or jitter.
    #[must_use]
    pub fn step_scroll_spring_synced(
        ctx: &Context,
        id: Id,
        glide_id: Id,
        target_row: Option<usize>,
        row_h: f32,
        viewport: f32,
        max_scroll: f32,
    ) -> Option<f32> {
        let mut entry = ctx.data(|d| d.get_temp::<ScrollSpring>(id))?;
        let l = look(ctx);
        let time = now(ctx);
        let max_scroll32 = max_scroll.max(0.);
        let max_scroll64 = f64::from(max_scroll32);
        if l.reduce_motion || !l.motion.lists.smooth_scroll {
            ctx.data_mut(|d| d.remove::<ScrollSpring>(id));
            return Some((entry.state.target as f32).clamp(0., max_scroll32));
        }
        // Single-source-of-truth edge-tracking mode: when chasing keyboard selection and a single
        // selection glide exists, advance `glide_id` ONCE here and derive the scroll offset
        // directly from it. This eliminates phase mismatch between competing springs at 30 Hz
        // key repeat vs 60-120 Hz display refresh, keeping the selection pill rock-steady at the
        // top or bottom edge while rows stream continuously underneath.
        if entry.follow_selection
            && let Some(row) = target_row
            && viewport > row_h
            && let Some(mut glide) = ctx.data(|d| d.get_temp::<ListGlideState>(glide_id))
        {
            let row_h64 = f64::from(row_h);
            let vp64 = f64::from(viewport);
            let target_y = row as f64 * row_h64;
            let max_jump = (vp64 * 0.85).clamp(row_h64 * 4., row_h64 * 14.);
            let sel_settled =
                Self::advance_list_glide(&mut glide.spring, target_y, max_jump, time, l);
            let sel_y = glide.spring.value;
            let min_off = (sel_y + row_h64 - vp64).max(0.);
            let max_off = sel_y.max(0.);
            let prev_off = entry.state.value;
            let off = prev_off.clamp(min_off, max_off).clamp(0., max_scroll64);
            let off_f32 = (off as f32).clamp(0., max_scroll32);
            let off_exact = f64::from(off_f32);
            let scrollable_mid = off > 0.5 && off < max_scroll64 - 0.5;
            let bottom_locked = !sel_settled
                && scrollable_mid
                && (off - min_off).abs() <= 0.5
                && (prev_off < min_off - 0.01 || glide.spring.velocity > 1.0);
            let top_locked = !sel_settled
                && scrollable_mid
                && (off - max_off).abs() <= 0.5
                && (prev_off > max_off + 0.01 || glide.spring.velocity < -1.0);
            glide.synced_time = time;
            glide.edge_locked = bottom_locked || top_locked;
            glide.render_y = if bottom_locked {
                Some(off_exact + vp64 - row_h64)
            } else if top_locked {
                Some(off_exact)
            } else {
                None
            };
            entry.state.value = off;
            entry.state.velocity = glide.spring.velocity;
            entry.state.last_time = time;
            ctx.data_mut(|d| {
                d.insert_temp(glide_id, glide);
                if sel_settled {
                    d.remove::<ScrollSpring>(id);
                } else {
                    d.insert_temp(id, entry);
                }
            });
            if !sel_settled {
                request_repaint_if_visible(ctx);
            }
            return Some(off_f32);
        }
        // Fallback for independent scroll springs ("Scroll to Tree", Shift+Arrow multi-select
        // where `list_backdrop` uses per-row pills and clears `glide_id`, or first frame before
        // `list_backdrop` initializes `glide_id`).
        let scroll_settled = entry.state.step(time, l, entry.spring, 0.25);
        let off = entry.state.value.clamp(0., max_scroll64);
        entry.state.value = off;
        if scroll_settled {
            ctx.data_mut(|d| d.remove::<ScrollSpring>(id));
        } else {
            ctx.data_mut(|d| d.insert_temp(id, entry));
            request_repaint_if_visible(ctx);
        }
        Some((off as f32).clamp(0., max_scroll32))
    }

    /// Return the destination offset of an active scroll spring, if any.
    #[must_use]
    pub fn scroll_spring_target(ctx: &Context, id: Id) -> Option<f32> {
        ctx.data(|d| {
            d.get_temp::<ScrollSpring>(id)
                .map(|s| s.state.target as f32)
        })
    }

    /// Arm or smoothly retarget a velocity-preserving, critically-damped scroll spring toward
    /// `target`. Repeated calls preserve momentum, while jumps exceeding `max_travel` snap close
    /// before gliding cleanly into the destination.
    pub fn chase_scroll(ctx: &Context, id: Id, current: f32, target: f32, max_travel: f32) {
        Self::chase_scroll_with(ctx, id, None, current, target, max_travel, Spring::Scroll);
    }

    /// Variant of [`Self::chase_scroll`] using `Spring::ListSelection` and seeding initial scroll
    /// momentum from `glide_id` so viewport scrolling matches the gliding selection pill seamlessly.
    pub fn chase_scroll_matched(
        ctx: &Context,
        id: Id,
        glide_id: Id,
        current: f32,
        target: f32,
        max_travel: f32,
    ) {
        Self::chase_scroll_with(
            ctx,
            id,
            Some(glide_id),
            current,
            target,
            max_travel,
            Spring::ListSelection,
        );
    }

    fn chase_scroll_with(
        ctx: &Context,
        id: Id,
        glide_id: Option<Id>,
        current: f32,
        target: f32,
        max_travel: f32,
        spring: Spring,
    ) {
        let l = look(ctx);
        let time = now(ctx);
        let max_dist = f64::from(max_travel).max(1.0);
        let current = f64::from(current);
        let target = f64::from(target);
        let follow_selection = glide_id.is_some();
        ctx.data_mut(|d| {
            if l.reduce_motion || !l.motion.lists.smooth_scroll {
                d.insert_temp(
                    id,
                    ScrollSpring {
                        state: SpringState {
                            value: target,
                            velocity: 0.,
                            target,
                            last_time: time,
                        },
                        spring,
                        follow_selection,
                    },
                );
                return;
            }
            if let Some(mut entry) = d.get_temp::<ScrollSpring>(id) {
                if follow_selection && entry.follow_selection {
                    // Keep `entry.state.value` driven strictly by `glide_id` in
                    // `step_scroll_spring_synced` rather than snapping it ahead independently.
                    entry.state.target = target;
                    entry.spring = spring;
                    d.insert_temp(id, entry);
                    return;
                }
                let dist = target - entry.state.value;
                if dist.abs() > max_dist + 1.0 {
                    let sign = dist.signum();
                    entry.state.value = target - sign * max_dist;
                    if entry.state.velocity * sign <= 0. {
                        entry.state.velocity = 0.;
                        entry.state.last_time = entry.state.last_time.max(time - (1.0 / 60.0));
                    }
                }
                entry.state.target = target;
                entry.spring = spring;
                entry.follow_selection = follow_selection;
                d.insert_temp(id, entry);
            } else if (target - current).abs() <= 0.5 {
                d.insert_temp(
                    id,
                    ScrollSpring {
                        state: SpringState {
                            value: target,
                            velocity: 0.,
                            target,
                            last_time: time,
                        },
                        spring,
                        follow_selection,
                    },
                );
            } else {
                let dist = target - current;
                let has_glide =
                    glide_id.is_some_and(|gid| d.get_temp::<ListGlideState>(gid).is_some());
                let start = if follow_selection && has_glide {
                    // Preserve the current viewport offset so `step_scroll_spring_synced` begins
                    // tracking only once the gliding pill actually reaches a viewport edge.
                    current
                } else if dist.abs() > max_dist {
                    target - dist.signum() * max_dist
                } else {
                    current
                };
                // Inherit live momentum from the gliding selection pill when crossing the viewport
                // edge so fallback springs never start from a dead stop behind a fast hold.
                let seed_vel = glide_id
                    .and_then(|gid| d.get_temp::<ListGlideState>(gid))
                    .map_or(0., |g| {
                        if g.spring.velocity * dist > 0. {
                            g.spring.velocity
                        } else {
                            0.
                        }
                    });
                d.insert_temp(
                    id,
                    ScrollSpring {
                        state: SpringState {
                            value: start,
                            velocity: seed_vel,
                            target,
                            last_time: time,
                        },
                        spring,
                        follow_selection,
                    },
                );
            }
        });
        ctx.request_repaint();
    }

    fn advance_list_glide(
        state: &mut SpringState,
        target_y: f64,
        max_jump: f64,
        time: f64,
        l: crate::tokens::Look,
    ) -> bool {
        let eps = 0.25_f64;
        let max_dist = max_jump.max(1.0);
        let was_settled = (state.value - state.target).abs() <= eps && state.velocity == 0.;
        if was_settled && state.target.to_bits() != target_y.to_bits() {
            state.last_time = state.last_time.max(time - (1.0 / 60.0));
        }
        let dist = target_y - state.value;
        if dist.abs() > max_dist + 1.0 {
            let sign = dist.signum();
            state.value = target_y - sign * max_dist;
            if state.velocity * sign <= 0. {
                state.velocity = 0.;
                state.last_time = state.last_time.max(time - (1.0 / 60.0));
            }
        }
        state.target = target_y;
        state.step(time, l, Spring::ListSelection, eps)
    }

    /// Velocity-preserving, critically-damped vertical glide for virtualized list selection
    /// highlights. Operates in `f64` content coordinates so multi-million-row lists never suffer
    /// `f32` quantization lockup, returning the current content `y` and normalized signed velocity.
    #[must_use]
    pub fn glide_list_selection(
        ctx: &Context,
        id: Id,
        target_y: f64,
        max_jump: f64,
    ) -> ListSelectionFrame {
        let l = look(ctx);
        let time = now(ctx);
        if l.reduce_motion || !l.motion.lists.selection_glide {
            ctx.data_mut(|d| {
                d.insert_temp(
                    id,
                    ListGlideState {
                        spring: SpringState {
                            value: target_y,
                            velocity: 0.,
                            target: target_y,
                            last_time: time,
                        },
                        synced_time: f64::NEG_INFINITY,
                        render_y: None,
                        edge_locked: false,
                    },
                );
            });
            return ListSelectionFrame {
                y: target_y,
                velocity_norm: 0.,
            };
        }
        let (y, velocity_norm, settled) = ctx.data_mut(|d| {
            let glide = d.get_temp_mut_or(
                id,
                ListGlideState {
                    spring: SpringState {
                        value: target_y,
                        velocity: 0.,
                        target: target_y,
                        last_time: time,
                    },
                    synced_time: f64::NEG_INFINITY,
                    render_y: None,
                    edge_locked: false,
                },
            );
            let already_stepped = glide.synced_time.to_bits() == time.to_bits()
                && glide.spring.target.to_bits() == target_y.to_bits();
            let (y, settled, edge_locked) = if already_stepped {
                let eps = 0.25_f64;
                let (omega, _) = Spring::ListSelection.params_for(l);
                let s = (glide.spring.value - glide.spring.target).abs() <= eps
                    && glide.spring.velocity.abs() <= eps * f64::from(omega);
                (
                    glide.render_y.unwrap_or(glide.spring.value),
                    s,
                    glide.edge_locked,
                )
            } else {
                glide.render_y = None;
                glide.edge_locked = false;
                let s = Self::advance_list_glide(&mut glide.spring, target_y, max_jump, time, l);
                (glide.spring.value, s, false)
            };
            let velocity_norm = if settled || edge_locked {
                0.
            } else {
                (glide.spring.velocity / 520.).tanh() as f32
            };
            (y, velocity_norm, settled)
        });
        if !settled {
            request_repaint_if_visible(ctx);
        }
        ListSelectionFrame { y, velocity_norm }
    }

    pub fn cancel_scroll_spring(ctx: &Context, id: Id) {
        ctx.data_mut(|d| d.remove::<ScrollSpring>(id));
    }

    /// Compute a frame-rate-independent scroll delta when a drag pointer enters or crosses
    /// the top/bottom auto-scroll edge bands of a list viewport.
    #[must_use]
    pub fn edge_auto_scroll_delta(
        ctx: &Context,
        viewport_min: f32,
        viewport_max: f32,
        pointer_pos: f32,
    ) -> f32 {
        const EDGE: f32 = 36.;
        const BASE_SPEED: f32 = 640.;
        if viewport_max <= viewport_min {
            return 0.;
        }
        let signed = if pointer_pos < viewport_min + EDGE {
            let depth = ((viewport_min + EDGE - pointer_pos) / EDGE).max(0.);
            -(0.18 + depth * depth * 0.82).clamp(0.18, 5.0)
        } else if pointer_pos > viewport_max - EDGE {
            let depth = ((pointer_pos - (viewport_max - EDGE)) / EDGE).max(0.);
            (0.18 + depth * depth * 0.82).clamp(0.18, 5.0)
        } else {
            return 0.;
        };
        let dt = ctx.input(|i| i.unstable_dt).clamp(1. / 240., 0.05);
        request_repaint_if_visible(ctx);
        signed * BASE_SPEED * dt
    }
}
