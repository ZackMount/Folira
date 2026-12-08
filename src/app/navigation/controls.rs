use super::{
    ARROWS, ControlSlots, EVENTS_PAGE_ROWS_KEY, EventsFocus, ListNav, clear_egui_focus,
    consume_list_key, consume_tab, panel_control_slots_key,
};
use crate::{
    app::{Action, App, Command, Context, Panel, events},
    browser::Op,
};
use egui::{Event, Id, Key, Modifiers, Rect};
use ui_kit::{components as c, tiles::NavDir};

impl App {
    /// Handle `Tab`, `Shift+Tab`, `Enter`, `Escape` (and `ArrowDown` in Events) when an
    /// embedded `TextEdit` inside `Panel::Server` or `Panel::Events` holds keyboard focus.
    pub(super) fn handle_panel_text_edit_keys(&mut self, ctx: &Context, text_id: Id) -> bool {
        for panel in [Panel::Server, Panel::Events] {
            let slots = ctx
                .data(|d| d.get_temp::<ControlSlots>(panel_control_slots_key(panel)))
                .unwrap_or_default();
            let Some(&(slot_idx, _)) = slots.text_inputs.iter().find(|(_, id)| *id == text_id)
            else {
                continue;
            };
            let count = slots.rects.len();
            let (tab, shift_tab, enter, esc, down) = ctx.input_mut(|i| {
                (
                    i.consume_key(Modifiers::NONE, Key::Tab),
                    i.consume_key(Modifiers::SHIFT, Key::Tab),
                    i.consume_key(Modifiers::NONE, Key::Enter),
                    i.consume_key(Modifiers::NONE, Key::Escape),
                    panel == Panel::Events && i.consume_key(Modifiers::NONE, Key::ArrowDown),
                )
            });
            if !(tab || shift_tab || enter || esc || down) {
                return true;
            }
            clear_egui_focus(ctx);
            c::set_keyboard_focus_visible(ctx, true);
            if panel == Panel::Server {
                if count > 0 {
                    self.nav.server = if tab {
                        (slot_idx + 1) % count
                    } else if shift_tab {
                        (slot_idx + count - 1) % count
                    } else {
                        slot_idx.min(count - 1)
                    };
                    self.nav.scroll_to_control = true;
                }
            } else {
                self.nav.events = if tab && slot_idx + 1 < count {
                    EventsFocus::Control(slot_idx + 1)
                } else if shift_tab && slot_idx > 0 {
                    EventsFocus::Control(slot_idx - 1)
                } else if enter || esc || down || tab || shift_tab {
                    EventsFocus::List
                } else {
                    EventsFocus::Control(slot_idx)
                };
            }
            ctx.request_repaint();
            return true;
        }
        false
    }

    pub(super) fn handle_control_panel_keys(&mut self, ctx: &Context, panel: Panel) {
        let slots = ctx
            .data(|d| d.get_temp::<ControlSlots>(panel_control_slots_key(panel)))
            .unwrap_or_default();
        let count = slots.rects.len();
        let (tab, shift_tab, arrow, activate, esc) = ctx.input_mut(|i| {
            let arrow = ARROWS
                .into_iter()
                .find_map(|(k, d)| i.consume_key(Modifiers::NONE, k).then_some(d));
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                arrow,
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if esc {
            c::set_keyboard_focus_visible(ctx, false);
            ctx.request_repaint();
            return;
        }
        if count == 0 {
            return;
        }
        let cursor = match panel {
            Panel::Inspector => &mut self.nav.inspector,
            Panel::Volumes => &mut self.nav.volumes,
            Panel::Server => &mut self.nav.server,
            _ => return,
        };
        if *cursor >= count {
            *cursor = 0;
        }
        let was_visible = c::keyboard_focus_visible(ctx);
        if tab || shift_tab || arrow.is_some() {
            if !was_visible {
                if shift_tab {
                    *cursor = count - 1;
                }
            } else if tab {
                *cursor = (*cursor + 1) % count;
            } else if shift_tab {
                *cursor = (*cursor + count - 1) % count;
            } else if let Some(dir) = arrow {
                *cursor = pick_control_neighbor(&slots.rects, *cursor, dir).unwrap_or(*cursor);
            }
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.scroll_to_control = true;
            ctx.request_repaint();
        } else if activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        }
    }

    pub(super) fn handle_events_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        if let EventsFocus::Control(idx) = self.nav.events {
            self.handle_events_control_keys(ctx, table, idx);
            return;
        }
        if let Some(reverse) = consume_tab(ctx) {
            let count = ctx
                .data(|d| d.get_temp::<ControlSlots>(panel_control_slots_key(Panel::Events)))
                .map_or(0, |s| s.rects.len());
            if count > 0 {
                c::set_keyboard_focus_visible(ctx, true);
                self.nav.events = EventsFocus::Control(if reverse { count - 1 } else { 0 });
                ctx.request_repaint();
            } else {
                self.monitor.focus_filter = events::FilterFocus::Focus;
                c::set_keyboard_focus_visible(ctx, true);
                ctx.request_repaint();
            }
            return;
        }
        let focus_f =
            crate::commands::consume_command(ctx, table, Command::FocusEventFilter, false);
        let (space, enter, copy, esc) = ctx.input_mut(|i| {
            let copy = i.events.iter().any(|e| matches!(e, Event::Copy))
                || i.consume_key(Modifiers::COMMAND, Key::C);
            if copy {
                i.events.retain(|e| !matches!(e, Event::Copy));
            }
            (
                i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Enter),
                copy,
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if focus_f {
            self.monitor.focus_filter = events::FilterFocus::Focus;
            ctx.request_repaint();
            return;
        }
        if space {
            self.dispatch(ctx, Action::Run(Command::EventPause));
            return;
        }
        if esc {
            if self.monitor.selected_seq.is_some() {
                self.monitor.selected_seq = None;
                ctx.request_repaint();
            } else if !self.monitor.criteria.path.is_empty() {
                let mut criteria = self.monitor.criteria.clone();
                criteria.path.clear();
                self.dispatch(
                    ctx,
                    Action::Browse(Op::Event(events::Action::Filter(criteria))),
                );
            }
            return;
        }
        self.handle_events_list_nav(ctx, table, enter, copy);
    }

    fn handle_events_list_nav(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
        enter: bool,
        copy: bool,
    ) {
        let page = ctx
            .data(|d| d.get_temp::<usize>(Id::new(EVENTS_PAGE_ROWS_KEY)))
            .unwrap_or(15)
            .max(1);
        let Ok(store) = self.files.engine.timeline.store.try_read() else {
            return;
        };
        if store.is_empty() {
            return;
        }
        let len = store.len();
        // `store.sequence(i)` is strictly ascending; binary-search in O(log N) instead of O(N).
        let current = self.monitor.selected_seq.and_then(|seq| {
            let mut lo = 0usize;
            let mut hi = len;
            while lo < hi {
                let mid = usize::midpoint(lo, hi);
                match store.sequence(mid).cmp(&seq) {
                    std::cmp::Ordering::Less => lo = mid + 1,
                    std::cmp::Ordering::Greater => hi = mid,
                    std::cmp::Ordering::Equal => return Some(mid),
                }
            }
            None
        });
        if enter || copy {
            if let Some(idx) = current {
                let path = store.row(idx).1.path;
                drop(store);
                if !path.as_os_str().is_empty() {
                    let act = if enter {
                        events::Action::Reveal(path)
                    } else {
                        events::Action::Copy(path)
                    };
                    self.dispatch(ctx, Action::Browse(Op::Event(act)));
                }
            }
            return;
        }
        let Some(action) = consume_list_key(ctx, table, Panel::Events, false, true) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        let target = match action {
            ListNav::Up(mv) => current.map_or(len - 1, |r| r.saturating_sub(mv.step(page, len))),
            ListNav::Down(mv) => current.map_or(0, |r| (r + mv.step(page, len)).min(len - 1)),
            ListNav::PageUp(_) => current.map_or(0, |r| r.saturating_sub(page)),
            ListNav::PageDown(_) => current.map_or(0, |r| (r + page).min(len - 1)),
            ListNav::Home(_) => 0,
            ListNav::End(_) => len - 1,
            ListNav::Escape | ListNav::Horiz(_) => return,
        };
        let seq = store.sequence(target);
        self.monitor.selected_seq = Some(seq);
        self.monitor.follow = crate::app::events::Follow::Off;
        self.monitor.scroll_row = Some(target);
        ctx.request_repaint();
    }

    fn handle_events_control_keys(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
        idx: usize,
    ) {
        let slots = ctx
            .data(|d| d.get_temp::<ControlSlots>(panel_control_slots_key(Panel::Events)))
            .unwrap_or_default();
        let count = slots.rects.len();
        if count == 0 {
            self.nav.events = EventsFocus::List;
            return;
        }
        let cur = idx.min(count - 1);
        let focus_f =
            crate::commands::consume_command(ctx, table, Command::FocusEventFilter, false);
        let (tab, shift_tab, arrow, activate, esc) = ctx.input_mut(|i| {
            let arrow = ARROWS
                .into_iter()
                .find_map(|(k, d)| i.consume_key(Modifiers::NONE, k).then_some(d));
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                arrow,
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if focus_f {
            self.monitor.focus_filter = events::FilterFocus::Focus;
            ctx.request_repaint();
            return;
        }
        if esc {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = EventsFocus::List;
            ctx.request_repaint();
        } else if tab {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = if cur + 1 < count {
                EventsFocus::Control(cur + 1)
            } else {
                EventsFocus::List
            };
            ctx.request_repaint();
        } else if shift_tab {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = if cur > 0 {
                EventsFocus::Control(cur - 1)
            } else {
                EventsFocus::List
            };
            ctx.request_repaint();
        } else if let Some(dir) = arrow {
            c::set_keyboard_focus_visible(ctx, true);
            match pick_control_neighbor(&slots.rects, cur, dir) {
                Some(next) => self.nav.events = EventsFocus::Control(next),
                None if dir == NavDir::Down => self.nav.events = EventsFocus::List,
                None => {}
            }
            ctx.request_repaint();
        } else if activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        }
    }
}

/// 2D spatial navigation over a panel's rendered control rects.
/// - `Left` / `Right` prefer neighbors sharing the same visual row, wrapping linearly across rows.
/// - `Up` / `Down` step to the nearest visual row above or below, choosing the closest horizontal match.
pub(crate) fn pick_control_neighbor(rects: &[Rect], cur: usize, dir: NavDir) -> Option<usize> {
    let n = rects.len();
    if n <= 1 || cur >= n {
        return None;
    }
    let r = rects[cur];
    let c = r.center();
    match dir {
        NavDir::Right => {
            let same_row = rects
                .iter()
                .enumerate()
                .filter(|&(i, cand)| {
                    i != cur
                        && overlap(r.top(), r.bottom(), cand.top(), cand.bottom()) > 2.0
                        && cand.center().x > c.x + 1.0
                })
                .min_by(|(_, a), (_, b)| {
                    (a.center().x - c.x)
                        .partial_cmp(&(b.center().x - c.x))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i);
            Some(same_row.unwrap_or((cur + 1) % n))
        }
        NavDir::Left => {
            let same_row = rects
                .iter()
                .enumerate()
                .filter(|&(i, cand)| {
                    i != cur
                        && overlap(r.top(), r.bottom(), cand.top(), cand.bottom()) > 2.0
                        && cand.center().x < c.x - 1.0
                })
                .min_by(|(_, a), (_, b)| {
                    (c.x - a.center().x)
                        .partial_cmp(&(c.x - b.center().x))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i);
            Some(same_row.unwrap_or((cur + n - 1) % n))
        }
        NavDir::Down => pick_vertical_neighbor(rects, cur, true),
        NavDir::Up => pick_vertical_neighbor(rects, cur, false),
    }
}

fn pick_vertical_neighbor(rects: &[Rect], cur: usize, down: bool) -> Option<usize> {
    const ROW_BAND: f32 = 14.0;
    let r = rects[cur];
    let c = r.center();
    let candidates: Vec<(usize, Rect, f32)> = rects
        .iter()
        .enumerate()
        .filter_map(|(i, &cand)| {
            if i == cur {
                return None;
            }
            let same_row = overlap(r.top(), r.bottom(), cand.top(), cand.bottom()) > 2.0;
            if same_row {
                return None;
            }
            let dy = if down {
                if cand.center().y <= c.y + 1.0 {
                    return None;
                }
                (cand.top() - r.bottom()).max(0.0)
            } else {
                if cand.center().y >= c.y - 1.0 {
                    return None;
                }
                (r.top() - cand.bottom()).max(0.0)
            };
            Some((i, cand, dy))
        })
        .collect();
    let min_dy = candidates
        .iter()
        .map(|(_, _, dy)| *dy)
        .fold(f32::INFINITY, f32::min);
    if !min_dy.is_finite() {
        return None;
    }
    candidates
        .into_iter()
        .filter(|(_, _, dy)| *dy <= min_dy + ROW_BAND)
        .min_by(|(_, a, dy_a), (_, b, dy_b)| {
            let ov_a = if overlap(r.left(), r.right(), a.left(), a.right()) > 1.0 {
                0.0
            } else {
                1.0
            };
            let ov_b = if overlap(r.left(), r.right(), b.left(), b.right()) > 1.0 {
                0.0
            } else {
                1.0
            };
            let dx_a = (a.center().x - c.x).abs();
            let dx_b = (b.center().x - c.x).abs();
            (ov_a, dx_a, *dy_a)
                .partial_cmp(&(ov_b, dx_b, *dy_b))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _, _)| i)
}

fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.0)
}
