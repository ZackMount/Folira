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
use ui_kit::components::ControlKey;

fn consume_search_input_keys(
    ctx: &Context,
    ac_open: bool,
    ac_accept_enter: bool,
) -> (bool, bool, bool, bool, bool) {
    ctx.input_mut(|i| {
        let moving = ac_open && (i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp));
        let enter = !ac_accept_enter && !moving && c::take_activation(i, &[Key::Enter]);
        (
            !ac_open && c::take_tab(i, false),
            c::take_tab(i, true),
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
                if self.files.model.filter.state.conditions().is_empty() {
                    crate::app::macos::hide_main(crate::NAME);
                } else {
                    self.dispatch(
                        ctx,
                        Action::Browse(crate::app::search::Action::ClearAdvanced.op()),
                    );
                }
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
        if c.ticket != self.files.model.ticket
            || c.rows_pending
            || c.rows.is_empty()
            || (!down && c.result_id().is_none())
        {
            return;
        }
        let current = self.files.model.selected.current_search_row(&c);
        let target_row = if down {
            usize::from(current == Some(0) && c.rows.len() > 1)
        } else {
            current.unwrap_or(0)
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
                && c.ticket == self.files.model.ticket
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
        self.nav.search = SearchFocus::Filter(idx);
        let Some(key) = c::toolbar_key(ctx) else {
            return;
        };
        if key == ControlKey::Tab(false) {
            c::set_keyboard_focus_visible(ctx, true);
            if idx < last {
                self.nav.search = SearchFocus::Filter(idx + 1);
            } else {
                self.focus_search_results(ctx, true);
            }
            ctx.request_repaint();
        } else if key == ControlKey::Tab(true) {
            c::set_keyboard_focus_visible(ctx, true);
            if idx > 0 {
                self.nav.search = SearchFocus::Filter(idx - 1);
            } else {
                self.nav.search = SearchFocus::Input;
                self.files.model.input_focus = InputFocus::FocusEnd;
            }
            ctx.request_repaint();
        } else if key == ControlKey::Arrow(c::NavDir::Up) {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.search = SearchFocus::Input;
            self.files.model.input_focus = InputFocus::FocusEnd;
            ctx.request_repaint();
        } else if key == ControlKey::Arrow(c::NavDir::Down) {
            c::set_keyboard_focus_visible(ctx, true);
            self.focus_search_results(ctx, true);
        } else if key == ControlKey::Activate {
            c::set_keyboard_focus_visible(ctx, true);
            self.nav.activate = true;
            ctx.request_repaint();
        } else if key == ControlKey::Esc {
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
        if c.ticket != self.files.model.ticket || c.rows_pending || c.rows.is_empty() {
            return;
        }
        let len = c.rows.len();
        let current = self.files.model.selected.current_search_row(&c);
        // Holding Up stops at row zero. A fresh Up moves to the search field.
        if let ListNav::Up(mv) = action
            && !mv.shift
            && !mv.repeat
            && current == Some(0)
        {
            drop(c);
            self.nav.search = SearchFocus::Input;
            self.files.model.input_focus = InputFocus::FocusEnd;
            ctx.request_repaint();
            return;
        }
        let current = current.or_else(|| {
            action.after_removal(self.files.model.selected.vacated_row(&c, false)?, len)
        });
        let Some((target, shift, fast_repeat)) =
            action.live_target(current, page, len, |i| c.live(c.at(i)))
        else {
            return;
        };
        let key = c.at(target);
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
