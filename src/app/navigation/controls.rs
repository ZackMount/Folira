use super::{
    ControlSlots, EVENTS_PAGE_ROWS_KEY, EventsFocus, clear_egui_focus, consume_list_key,
    consume_tab, panel_control_slots_key,
};
use crate::{
    app::{Action, App, Command, Context, Panel, events},
    browser::Op,
};
use egui::{Event, Id, Key, Modifiers};
use ui_kit::components::{self as c, ControlKey, NavDir, pick_control_neighbor};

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
                    c::take_tab(i, false),
                    c::take_tab(i, true),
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
        let key = c::control_key(ctx, c::ControlKind::Click);
        if key == Some(ControlKey::Esc) {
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
        if matches!(key, Some(ControlKey::Tab(_) | ControlKey::Arrow(_))) {
            if !was_visible {
                if key == Some(ControlKey::Tab(true)) {
                    *cursor = count - 1;
                }
            } else if key == Some(ControlKey::Tab(false)) {
                *cursor = (*cursor + 1) % count;
            } else if key == Some(ControlKey::Tab(true)) {
                *cursor = (*cursor + count - 1) % count;
            } else if let Some(ControlKey::Arrow(dir)) = key {
                *cursor = pick_control_neighbor(&slots.rects, *cursor, dir).unwrap_or(*cursor);
            }
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.scroll_to_control = true;
            ctx.request_repaint();
        } else if key == Some(ControlKey::Activate) {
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
        let Some((target, ..)) = action.target(current, page, len, len - 1) else {
            return;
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
        let key = c::control_key(ctx, c::ControlKind::Click);
        if focus_f {
            self.monitor.focus_filter = events::FilterFocus::Focus;
            ctx.request_repaint();
            return;
        }
        if key == Some(ControlKey::Esc) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = EventsFocus::List;
            ctx.request_repaint();
        } else if key == Some(ControlKey::Tab(false)) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = if cur + 1 < count {
                EventsFocus::Control(cur + 1)
            } else {
                EventsFocus::List
            };
            ctx.request_repaint();
        } else if key == Some(ControlKey::Tab(true)) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.events = if cur > 0 {
                EventsFocus::Control(cur - 1)
            } else {
                EventsFocus::List
            };
            ctx.request_repaint();
        } else if let Some(ControlKey::Arrow(dir)) = key {
            c::set_keyboard_focus_visible(ctx, true);
            match pick_control_neighbor(&slots.rects, cur, dir) {
                Some(next) => self.nav.events = EventsFocus::Control(next),
                None if dir == NavDir::Down => self.nav.events = EventsFocus::List,
                None => {}
            }
            ctx.request_repaint();
        } else if key == Some(ControlKey::Activate) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        }
    }
}
