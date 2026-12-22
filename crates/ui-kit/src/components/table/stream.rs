//! Presentation shared by high-volume append-only tables.
use super::{ScrollMetrics, table_row_hover};
use crate::{
    motion::{ScalarTrack, WaveClock, request_repaint_if_visible},
    tokens::{self, Tone},
};
use egui::{Context, Id, Rect, Response, Ui, vec2};

const RECENT: u64 = 32;

#[derive(Clone, Copy)]
pub struct RowArrivals {
    id: Id,
    baseline: u64,
    latest: u64,
    clock: Option<WaveClock>,
}

impl RowArrivals {
    #[must_use]
    pub fn new(ctx: &Context, id: Id, latest: u64) -> Self {
        let id = id.with(("row-arrivals", ctx.viewport_id()));
        let previous = ctx.data_mut(|d| std::mem::replace(d.get_temp_mut_or(id, latest), latest));
        if latest < previous {
            ctx.data_mut(|d| {
                for slot in 0..RECENT {
                    d.remove::<(u64, WaveClock)>(id.with(slot));
                }
            });
        }
        Self {
            id,
            baseline: previous,
            latest,
            clock: if latest > previous && tokens::look(ctx).motion.lists.selection_glide {
                WaveClock::start(ctx)
            } else {
                None
            },
        }
    }

    // A sequence jump may skip millions of records. Recycle only the slots
    // actually displayed, so neither CPU work nor memory grows with the gap.
    fn slot(self, ctx: &Context, seq: u64) -> Option<(Id, WaveClock)> {
        if seq <= self.latest.saturating_sub(RECENT) || seq > self.latest {
            return None;
        }
        let id = self.id.with(seq % RECENT);
        // Rows first seen by scrolling through history didn't just arrive.
        let clock = if seq > self.baseline {
            let clock = self.clock?;
            ctx.data_mut(|d| d.insert_temp(id, (seq, clock)));
            clock
        } else {
            let (stored, clock) = ctx.data(|d| d.get_temp::<(u64, WaveClock)>(id))?;
            if stored != seq {
                return None;
            }
            clock
        };
        Some((id, clock))
    }

    pub fn show<R>(
        self,
        ui: &mut Ui,
        seq: u64,
        response: &Response,
        selected: bool,
        tone: Tone,
        draw: impl FnOnce(&mut Ui, Rect) -> R,
    ) -> R {
        let rect = response.rect;
        table_row_hover(ui, rect, response.hovered() && !selected);
        let Some((id, clock)) = self.slot(ui.ctx(), seq) else {
            return draw(ui, rect);
        };
        let Some((alpha, dx)) = clock
            .row_arrival(ui.ctx(), 0, 10.)
            .filter(|_| tokens::look(ui.ctx()).motion.lists.selection_glide)
        else {
            ui.ctx().data_mut(|d| d.remove::<(u64, WaveClock)>(id));
            return draw(ui, rect);
        };
        request_repaint_if_visible(ui.ctx());
        let tint = tokens::palette(ui.ctx()).tone(tone).bg;
        ui.painter()
            .rect_filled(rect, 0., tint.gamma_multiply(0.55 * (1. - alpha)));
        let opacity = ui.opacity();
        ui.multiply_opacity(alpha);
        let result = draw(ui, rect.translate(vec2(dx, 0.)));
        ui.set_opacity(opacity);
        result
    }
}

#[derive(Clone, Copy)]
pub enum FollowEdge {
    Top,
    Bottom,
}

#[derive(Clone, Copy)]
pub struct FollowResult {
    pub offset: Option<f64>,
    pub reached: bool,
    pub stopped: bool,
}

impl ScrollMetrics {
    /// Both orientations share the same spring. Only scrolling away from the
    /// live edge detaches follow, and only in the table under the pointer.
    #[must_use]
    pub fn follow(
        self,
        ctx: &Context,
        id: Id,
        edge: Option<FollowEdge>,
        jump: bool,
        max_scroll: f64,
        row_height: f32,
    ) -> FollowResult {
        let spring = id.with("scroll-spring");
        let previous = ctx.data_mut(|d| {
            std::mem::replace(
                d.get_temp_mut_or(id.with("was-following"), false),
                edge.is_some(),
            )
        });
        let mut result = FollowResult {
            offset: None,
            reached: false,
            stopped: false,
        };
        let Some(edge) = edge else {
            if previous {
                ScalarTrack::cancel_scroll_spring(ctx, spring);
            }
            return result;
        };
        let (sign, target) = match edge {
            FollowEdge::Top => (-1., 0.),
            FollowEdge::Bottom => (1., max_scroll),
        };
        let distance = (target - self.offset) * sign;
        let user_took_over = ctx.input(|i| {
            i.pointer.hover_pos().is_some_and(|p| self.rect.contains(p))
                && (i.smooth_scroll_delta.y * sign as f32 > 0.5
                    || i.raw_scroll_delta.y * sign as f32 > 0.5
                    || (i.pointer.primary_down() && !jump && previous && distance > 2.))
        });
        if user_took_over {
            ScalarTrack::cancel_scroll_spring(ctx, spring);
            ctx.data_mut(|d| d.insert_temp(id.with("was-following"), false));
            result.stopped = true;
            return result;
        }
        if jump || !previous {
            if distance <= 1. {
                ScalarTrack::cancel_scroll_spring(ctx, spring);
                result.offset = Some(target);
                result.reached = true;
                return result;
            }
            if ScalarTrack::scroll_spring_target(ctx, spring)
                .is_none_or(|t| (t - target).abs() > 0.5)
            {
                ScalarTrack::chase_scroll(
                    ctx,
                    spring,
                    self.offset,
                    target,
                    f64::from((self.viewport * 2.5).max(row_height * 20.)),
                );
            }
        }
        if let Some(off) = ScalarTrack::step_scroll_spring(ctx, spring) {
            let value = off.clamp(0., max_scroll);
            result.offset = Some(value);
            result.reached = (target - value).abs() <= 1.;
        } else if jump || !previous || distance > 2. {
            result.offset = Some(target);
            result.reached = true;
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{self, Look, Palette};
    use egui::{Event, Modifiers, MouseWheelUnit, Pos2, RawInput, pos2};
    use std::collections::HashSet;

    #[test]
    fn arrivals_skip_history_and_reuse_only_the_visible_tail() {
        let ctx = Context::default();
        let look = Look::default();
        theme::apply(&ctx, look, Palette::new(true, look.accent));
        let key = Id::new("test-feed");
        let mut slots = HashSet::new();
        let run = |latest| RowArrivals::new(&ctx, key, latest);
        assert_eq!(run(9).slot(&ctx, 9), None);
        let batch = run(12);
        let fresh = batch.slot(&ctx, 11).expect("visible arrival");
        let next = run(12);
        assert_eq!(next.slot(&ctx, 11), Some(fresh));
        assert_eq!(next.slot(&ctx, 12), None);
        let restarted = run(11);
        assert_eq!(restarted.slot(&ctx, 11), None);
        for end in [1_000_000_000, u64::MAX - 100, u64::MAX] {
            let jump = run(end);
            assert_eq!(jump.slot(&ctx, end - RECENT), None);
            for seq in end - RECENT + 1..=end {
                slots.insert(jump.slot(&ctx, seq).expect("new in view").0);
            }
        }
        assert_eq!(slots.len(), RECENT as usize);
        assert_eq!(run(0).slot(&ctx, 0), None);
        assert!(run(1).slot(&ctx, 1).is_some());
    }

    #[test]
    fn live_edges_obey_the_same_pointer_takeover_and_reduce_motion_rules() {
        for (edge, target, away) in [(FollowEdge::Top, 0., -9.), (FollowEdge::Bottom, 500., 9.)] {
            let ctx = Context::default();
            let look = Look {
                reduce_motion: true,
                ..Look::default()
            };
            theme::apply(&ctx, look, Palette::new(false, look.accent));
            let id = Id::new("follow");
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(300., 120.));
            let metrics = ScrollMetrics {
                rect,
                offset: 150.,
                viewport: 120.,
            };
            let run = |time, pointer, delta: f32, stopped: bool| {
                let raw = RawInput {
                    time: Some(time),
                    events: vec![
                        Event::PointerMoved(pointer),
                        Event::MouseWheel {
                            unit: MouseWheelUnit::Point,
                            delta: vec2(0., delta),
                            modifiers: Modifiers::default(),
                        },
                    ],
                    ..RawInput::default()
                };
                drop(ctx.run(raw, |ctx| {
                    let f = metrics.follow(ctx, id, Some(edge), true, 500., 24.);
                    assert_eq!(f.stopped, stopped);
                    assert_eq!(f.reached, !stopped);
                    assert_eq!(f.offset, (!stopped).then_some(target));
                }));
            };
            run(0., pos2(400., 10.), away, false);
            run(1., rect.center(), -away, false);
            run(2., rect.center(), away, true);
            run(3., pos2(400., 10.), 0., false);
        }
    }
}
