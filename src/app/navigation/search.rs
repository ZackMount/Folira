use super::{
    ListNav, SEARCH_PAGE_ROWS_KEY, SearchFocus, clear_egui_focus, consume_list_key, consume_tab,
};
use crate::{
    app::{Action, App, Command, Context, Panel},
    browser::{InputFocus, Op},
    preferences::SearchEnterMode,
};
use egui::{Id, Key, Modifiers};
use ui_kit::components as c;

fn consume_search_input_keys(
    ctx: &Context,
    ac_open: bool,
    ac_accept_enter: bool,
) -> (bool, bool, bool, bool, bool) {
    ctx.input_mut(|i| {
        let mut enter = false;
        let moving = ac_open && (i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp));
        if !ac_accept_enter && !moving {
            i.events.retain(|ev| {
                if !enter
                    && let egui::Event::Key {
                        key: Key::Enter,
                        modifiers,
                        pressed: true,
                        repeat: false,
                        ..
                    } = ev
                    && *modifiers == Modifiers::NONE
                {
                    enter = true;
                    return false;
                }
                true
            });
        }
        (
            !ac_open && i.consume_key(Modifiers::NONE, Key::Tab),
            i.consume_key(Modifiers::SHIFT, Key::Tab),
            !ac_open && i.consume_key(Modifiers::NONE, Key::ArrowDown),
            enter,
            !ac_open && i.consume_key(Modifiers::NONE, Key::Escape),
        )
    })
}

impl App {
    pub(super) fn handle_search_input_keys(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
    ) {
        let ac_open = crate::panels::search::autocomplete_open(ctx);
        let ac_accept_enter = ac_open && crate::panels::search::autocomplete_user_selected(ctx);
        let reveal_pressed = crate::commands::consume_command(ctx, table, Command::Reveal, false);
        let (tab, shift_tab, down, enter, esc) =
            consume_search_input_keys(ctx, ac_open, ac_accept_enter);
        if enter && ac_open {
            crate::panels::search::autocomplete_dismiss(ctx);
        }
        if tab {
            clear_egui_focus(ctx);
            c::set_keyboard_focus_visible(ctx, true);
            self.files.model.input_focus = InputFocus::Blur;
            self.nav.search = SearchFocus::Filter(0);
            ctx.request_repaint();
            return;
        }
        if shift_tab {
            clear_egui_focus(ctx);
            c::set_keyboard_focus_visible(ctx, true);
            self.focus_search_results(ctx, false);
            return;
        }
        if esc {
            if self.files.model.filter.state.text.is_empty() {
                crate::app::macos::hide_main(crate::NAME);
            } else {
                self.dispatch(ctx, Action::Browse(Op::Text(String::new())));
                self.files.model.input_focus = InputFocus::Focus;
            }
            ctx.request_repaint();
            return;
        }
        if !down && !enter && !reveal_pressed {
            return;
        }
        self.commit_search_history(ctx);
        c::set_keyboard_focus_visible(ctx, true);
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        if c.ticket != self.files.model.ticket || c.result_id().is_none() || c.rows.is_empty() {
            return;
        }
        let target_row = if down {
            usize::from(self.files.model.selected.search_cursor == Some(0) && c.rows.len() > 1)
        } else {
            self.files
                .model
                .selected
                .search_cursor
                .filter(|&r| r < c.rows.len())
                .unwrap_or(0)
        };
        let key = c.at(target_row);
        if !c.live(key) {
            return;
        }
        self.files
            .model
            .selected
            .select(&c, key, Some(target_row), Modifiers::NONE);
        self.files.model.selected.scroll_search = Some(target_row);
        let sync_res = self.files.sync_quick_look(&c);
        drop(c);
        if let Err(e) = sync_res {
            self.error(ctx, &e);
        }
        if reveal_pressed {
            clear_egui_focus(ctx);
            self.files.model.input_focus = InputFocus::Blur;
            self.nav.search = SearchFocus::Results;
            self.dispatch(ctx, Action::Run(Command::Reveal));
        } else if enter && self.state.general.search.search_enter == SearchEnterMode::OpenFirst {
            self.dispatch(ctx, Action::Run(Command::OpenItem));
        } else {
            clear_egui_focus(ctx);
            self.files.model.input_focus = InputFocus::Blur;
            self.nav.search = SearchFocus::Results;
        }
        ctx.request_repaint();
    }

    pub(in crate::app) fn focus_search_results(&mut self, ctx: &Context, select_if_empty: bool) {
        clear_egui_focus(ctx);
        self.files.model.input_focus = InputFocus::Blur;
        self.nav.search = SearchFocus::Results;
        if select_if_empty && self.files.model.selected.primary.is_none() {
            let catalog = self.files.engine.catalog.clone();
            if let Ok(c) = catalog.try_read()
                && !c.rows_pending
                && !c.rows.is_empty()
            {
                let key = c.at(0);
                if c.live(key) {
                    self.files
                        .model
                        .selected
                        .select(&c, key, Some(0), Modifiers::NONE);
                    self.files.model.selected.scroll_search = Some(0);
                }
            }
        }
        ctx.request_repaint();
    }

    pub(super) fn handle_search_panel_keys(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
    ) {
        if let SearchFocus::Filter(idx) = self.nav.search {
            self.handle_search_filter_keys(ctx, idx);
            return;
        }
        if let Some(reverse) = consume_tab(ctx) {
            c::set_keyboard_focus_visible(ctx, true);
            if reverse {
                self.nav.search = SearchFocus::Filter(crate::panels::search::last_filter_slot(ctx));
            } else {
                self.nav.search = SearchFocus::Input;
                self.files.model.input_focus = InputFocus::Focus;
            }
            ctx.request_repaint();
            return;
        }
        self.handle_search_list_keys(ctx, table);
    }

    fn handle_search_filter_keys(&mut self, ctx: &Context, idx: u8) {
        let last = crate::panels::search::last_filter_slot(ctx);
        let idx = idx.min(last);
        let (tab, shift_tab, left, right, up, down, activate, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Space)
                    || i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if tab || right {
            c::set_keyboard_focus_visible(ctx, true);
            if idx < last {
                self.nav.search = SearchFocus::Filter(idx + 1);
            } else {
                self.focus_search_results(ctx, true);
            }
            ctx.request_repaint();
        } else if shift_tab || left {
            c::set_keyboard_focus_visible(ctx, true);
            if idx > 0 {
                self.nav.search = SearchFocus::Filter(idx - 1);
            } else {
                self.nav.search = SearchFocus::Input;
                self.files.model.input_focus = InputFocus::FocusEnd;
            }
            ctx.request_repaint();
        } else if up {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.search = SearchFocus::Input;
            self.files.model.input_focus = InputFocus::FocusEnd;
            ctx.request_repaint();
        } else if down {
            c::set_keyboard_focus_visible(ctx, true);
            self.focus_search_results(ctx, true);
        } else if activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        } else if esc {
            self.nav.search = SearchFocus::Input;
            self.files.model.input_focus = InputFocus::Focus;
            ctx.request_repaint();
        }
    }

    fn handle_search_list_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) {
        let page = ctx
            .data(|d| d.get_temp::<usize>(Id::new(SEARCH_PAGE_ROWS_KEY)))
            .unwrap_or(15)
            .max(1);
        let Some(action) = consume_list_key(ctx, table, Panel::Search, true, true) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        self.nav.search = SearchFocus::Results;
        match action {
            ListNav::Escape => {
                self.files.model.selected.clear();
                self.nav.search = SearchFocus::Input;
                self.files.model.input_focus = InputFocus::Focus;
                ctx.request_repaint();
                return;
            }
            ListNav::Horiz(dx) => {
                self.files.model.selected.search_horiz_delta += dx;
                ctx.request_repaint();
                return;
            }
            _ => {}
        }
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        if c.rows_pending || c.rows.is_empty() {
            return;
        }
        let len = c.rows.len();
        let current = self
            .files
            .model
            .selected
            .search_cursor
            .filter(|&row| row < len && self.files.model.selected.primary == Some(c.at(row)));
        let (target, shift, fast_repeat) = match action {
            ListNav::Up(mv) => {
                // Only hop up to the Search input on a deliberate non-repeat press at row 0;
                // holding ArrowUp to fly back to the top stops cleanly at row 0.
                if !mv.shift && !mv.repeat && current == Some(0) {
                    drop(c);
                    self.nav.search = SearchFocus::Input;
                    self.files.model.input_focus = InputFocus::FocusEnd;
                    ctx.request_repaint();
                    return;
                }
                let step = mv.step(page, len);
                (
                    current.map_or(0, |r| r.saturating_sub(step)),
                    mv.shift,
                    mv.repeat && step > 1,
                )
            }
            ListNav::Down(mv) => {
                let step = mv.step(page, len);
                (
                    current.map_or(0, |r| (r + step).min(len - 1)),
                    mv.shift,
                    mv.repeat && step > 1,
                )
            }
            ListNav::PageUp(s) => (current.map_or(0, |r| r.saturating_sub(page)), s, false),
            ListNav::PageDown(s) => (current.map_or(0, |r| (r + page).min(len - 1)), s, false),
            ListNav::Home(s) => (0, s, false),
            ListNav::End(s) => (len - 1, s, false),
            ListNav::Escape | ListNav::Horiz(_) => return,
        };
        let key = c.at(target);
        if !c.live(key) {
            return;
        }
        let mods = if shift {
            Modifiers::SHIFT
        } else {
            Modifiers::NONE
        };
        self.files
            .model
            .selected
            .select(&c, key, Some(target), mods);
        self.files.model.selected.scroll_search = Some(target);
        let sync_res = if fast_repeat {
            self.nav.quick_look_deferred = true;
            Ok(())
        } else {
            self.nav.quick_look_deferred = false;
            self.files.sync_quick_look(&c)
        };
        drop(c);
        if let Err(e) = sync_res {
            self.error(ctx, &e);
        }
        ctx.request_repaint();
    }
}
