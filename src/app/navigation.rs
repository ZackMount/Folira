mod controls;
mod disk;
pub(crate) mod list;
mod search;
#[cfg(test)]
mod tests;
mod treemap;

pub(crate) use controls::pick_control_neighbor;
use list::{ListNav, clear_list_accel, consume_list_key, sync_list_accel_release};

use super::{Action, App, Command, Context, Panel};
use crate::browser::{InputFocus, Op};
use egui::{Event, Id, Key, Modifiers, PointerButton, Rect};
use ui_kit::{components as c, theme::TEXT, tiles::NavDir};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ImeState {
    #[default]
    Idle,
    Composing,
}

impl ImeState {
    pub(super) fn is_composing(self) -> bool {
        self == Self::Composing
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchFocus {
    #[default]
    Input,
    /// The five input controls precede scope, type and saved-search actions.
    Filter(u8),
    Results,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeFocus {
    #[default]
    List,
    /// Focused toolbar item (`0 = Back`, `1 = Forward`, `2 = Metric`, `3 = Volume`).
    Toolbar(u8),
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventsFocus {
    #[default]
    List,
    /// Focused toolbar or filter bar control slot.
    Control(usize),
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtensionsFocus {
    #[default]
    List,
    /// Source, export, find, clear.
    Control(u8),
}

/// Scoped intra-panel keyboard focus state owned by `App` and read declaratively by panels.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelFocus {
    pub active_panel: Option<Panel>,
    pub search: SearchFocus,
    pub tree: TreeFocus,
    pub events: EventsFocus,
    pub extensions: ExtensionsFocus,
    pub inspector: usize,
    pub volumes: usize,
    pub server: usize,
    pub activate: bool,
    pub scroll_to_control: bool,
    pub(super) quick_look_deferred: bool,
}

pub(crate) const SEARCH_INPUT_ID_KEY: &str = "folira-search-input-id";
pub(crate) const SEARCH_PAGE_ROWS_KEY: &str = "folira-search-page-rows";
pub(crate) const TREE_PAGE_ROWS_KEY: &str = "folira-tree-page-rows";
pub(crate) const EXT_PAGE_ROWS_KEY: &str = "folira-ext-page-rows";
pub(crate) const EVENTS_PAGE_ROWS_KEY: &str = "folira-events-page-rows";
pub(crate) const TREEMAP_BLOCKS_KEY: &str = "folira-treemap-visible-blocks";

/// Per-panel layout metadata captured during the previous frame so `Tab` and arrow keys
/// navigate exact visual control grids and hand off cleanly to embedded `TextEdit` slots.
#[derive(Default, Clone)]
pub(crate) struct ControlSlots {
    pub rects: Vec<Rect>,
    pub text_inputs: Vec<(usize, Id)>,
}

pub(crate) fn panel_control_slots_key(panel: Panel) -> Id {
    Id::new(("folira-panel-control-slots", panel))
}

impl App {
    pub(super) fn update_ime_state(&mut self, ctx: &Context) {
        ctx.input(|i| {
            for ev in &i.events {
                if let Event::Ime(ime) = ev {
                    match ime {
                        egui::ImeEvent::Preedit(s) => {
                            self.ime = if s.is_empty() {
                                ImeState::Idle
                            } else {
                                ImeState::Composing
                            };
                        }
                        egui::ImeEvent::Commit(_) | egui::ImeEvent::Disabled => {
                            self.ime = ImeState::Idle;
                        }
                        egui::ImeEvent::Enabled => {}
                    }
                }
            }
        });
    }

    pub(super) fn run_nav_command(&mut self, ctx: &Context, cmd: Command) {
        match cmd {
            Command::DiskBack => self.dispatch(ctx, Action::Browse(Op::DiskBack)),
            Command::DiskForward => self.dispatch(ctx, Action::Browse(Op::DiskForward)),
            Command::DiskUp => self.dispatch(ctx, Action::Browse(Op::DiskUp)),
            Command::NextWorkspace => self.cycle_workspace(ctx, false),
            Command::PrevWorkspace => self.cycle_workspace(ctx, true),
            Command::SelectAll => self.select_all_focused(ctx),
            Command::ZoomIn => self.adjust_text_size(ctx, 1.0),
            Command::ZoomOut => self.adjust_text_size(ctx, -1.0),
            Command::ZoomReset => self.reset_text_size(ctx),
            Command::FocusEventFilter => {
                self.focus_panel(Panel::Events);
                self.monitor.focus_filter = super::events::FilterFocus::Focus;
            }
            Command::FocusSearch => {
                if self.state.tiles.focused() == Some(Panel::Events)
                    && !self.state.tiles.is_open(Panel::Search)
                {
                    self.monitor.focus_filter = super::events::FilterFocus::Focus;
                } else {
                    self.focus_panel(Panel::Search);
                    self.files.model.input_focus = InputFocus::Focus;
                }
            }
            Command::JumpTop
            | Command::JumpBottom
            | Command::ExpandSubtree
            | Command::MapZoomIn
            | Command::MapZoomOut
            | Command::MapZoomReset
            | Command::MapPanUp
            | Command::MapPanDown
            | Command::MapPanLeft
            | Command::MapPanRight
            | Command::FocusPaneUp
            | Command::FocusPaneDown
            | Command::FocusPaneLeft
            | Command::FocusPaneRight
            | Command::NextPane
            | Command::PrevPane
            | Command::ResizePaneUp
            | Command::ResizePaneDown
            | Command::ResizePaneLeft
            | Command::ResizePaneRight
            | Command::PrevTab
            | Command::NextTab => {}
            _ => unreachable!("nav command"),
        }
    }

    pub(super) fn handle_mouse_shortcuts(&mut self, ctx: &Context) {
        let clicked_any = ctx.input(|i| {
            i.events
                .iter()
                .any(|ev| matches!(ev, Event::PointerButton { pressed: true, .. }))
        });
        if clicked_any {
            c::set_keyboard_focus_visible(ctx, false);
        }
        if self.overlays.host.active().is_some()
            || self.confirmation().is_some()
            || self.prefs.is_recording()
        {
            return;
        }
        let (back, forward) = ctx.input(|i| {
            let mut back = false;
            let mut forward = false;
            for ev in &i.events {
                if let Event::PointerButton {
                    button,
                    pressed: true,
                    ..
                } = ev
                {
                    match button {
                        PointerButton::Extra1 => back = true,
                        PointerButton::Extra2 => forward = true,
                        _ => {}
                    }
                }
            }
            (back, forward)
        });
        if back {
            self.dispatch(ctx, Action::Browse(Op::DiskBack));
        }
        if forward {
            self.dispatch(ctx, Action::Browse(Op::DiskForward));
        }
    }

    pub(super) fn adjust_text_size(&mut self, ctx: &Context, delta: f32) {
        let next = (self.state.look.text_size + delta).clamp(*TEXT.start(), *TEXT.end());
        if (next - self.state.look.text_size).abs() > 1e-4 {
            self.state.look.text_size = (next * 2.).round() / 2.;
            ctx.request_repaint();
        }
    }

    pub(super) fn reset_text_size(&mut self, ctx: &Context) {
        let def = ui_kit::theme::Look::default().text_size;
        if (self.state.look.text_size - def).abs() > 1e-4 {
            self.state.look.text_size = def;
            ctx.request_repaint();
        }
    }

    pub(super) fn cycle_workspace(&mut self, ctx: &Context, reverse: bool) {
        let len = self.state.tiles.len();
        if len <= 1 {
            return;
        }
        let cur = self.state.tiles.current();
        let next = if reverse {
            (cur + len - 1) % len
        } else {
            (cur + 1) % len
        };
        self.state.tiles.switch(next);
        self.on_workspace_switched(ctx);
    }

    pub(super) fn on_workspace_switched(&mut self, ctx: &Context) {
        clear_egui_focus(ctx);
        if matches!(
            self.files.model.input_focus,
            InputFocus::Focus | InputFocus::FocusEnd
        ) {
            self.files.model.input_focus = InputFocus::Blur;
        }
        self.nav.tree = TreeFocus::List;
        self.nav.search = SearchFocus::Results;
        self.nav.events = EventsFocus::List;
        self.nav.extensions = ExtensionsFocus::List;
        clear_list_accel(ctx);
        ctx.request_repaint();
    }

    pub(super) fn select_all_focused(&mut self, ctx: &Context) {
        let Some(panel) = self.state.tiles.focused() else {
            return;
        };
        let catalog = self.files.engine.catalog.clone();
        let Ok(c) = catalog.try_read() else {
            return;
        };
        match panel {
            Panel::Search if !c.rows_pending && !c.rows.is_empty() => {
                self.files.model.selected.select_all_search(&c);
                ctx.request_repaint();
            }
            Panel::Tree if !c.disk.tree.is_empty() => {
                let Some(disk) = &self.files.model.disk else {
                    return;
                };
                self.files.model.selected.select_all_tree(&c, disk.volume);
                ctx.request_repaint();
            }
            _ => {}
        }
    }

    pub(super) fn handle_keyboard_navigation(
        &mut self,
        ctx: &Context,
        table: &[crate::commands::Spec],
    ) {
        self.nav.activate = false;
        self.nav.scroll_to_control = false;
        self.nav.active_panel = self.state.tiles.focused();
        if sync_list_accel_release(ctx, self.nav.active_panel) && self.nav.quick_look_deferred {
            self.nav.quick_look_deferred = false;
            let catalog = self.files.engine.catalog.clone();
            if let Ok(c) = catalog.try_read()
                && let Err(e) = self.files.sync_quick_look(&c)
            {
                self.error(ctx, &e);
            }
        }
        if self.nav.active_panel != Some(Panel::Map) {
            treemap::release_treemap_key_pan(ctx);
        }
        if self.overlays.host.active().is_some()
            || self.confirmation().is_some()
            || self.prefs.is_recording()
            || egui::Popup::is_any_open(ctx)
        {
            clear_list_accel(ctx);
            treemap::release_treemap_key_pan(ctx);
            return;
        }
        // Disarm egui's built-in Focus::begin_pass Tab/Arrow focus traversal in the main
        // workspace so non-text widgets (buttons, pills, switches, tabs) never steal
        // Memory::focused() and jam subsequent keyboard navigation or type-to-search.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if let Some(focused_id) = ctx.memory(egui::Memory::focused)
            && !c::is_text_input_id(ctx, focused_id)
        {
            clear_egui_focus(ctx);
        }

        let focused_text = ctx.memory(egui::Memory::focused);
        if self.ime.is_composing()
            || ctx.input(|i| {
                i.events
                    .iter()
                    .any(|e| matches!(e, Event::Ime(egui::ImeEvent::Commit(_))))
            })
        {
            // Starting a CJK IME composition anywhere inside the Search panel (results or
            // filter pills) must immediately hand focus to the search box on the first keystroke.
            if focused_text.is_none() && self.state.tiles.focused() == Some(Panel::Search) {
                let _ = self.handle_type_to_search(ctx);
            }
            return;
        }

        if self.handle_global_pane_keys(ctx, table) {
            self.nav.active_panel = self.state.tiles.focused();
            return;
        }

        let search_id = ctx.data(|d| d.get_temp::<Id>(Id::new(SEARCH_INPUT_ID_KEY)));
        let search_focused = search_id.is_some() && focused_text == search_id;
        if search_focused {
            self.nav.search = SearchFocus::Input;
            self.handle_search_input_keys(ctx, table);
            return;
        }
        if self.nav.search == SearchFocus::Input {
            self.nav.search = SearchFocus::Results;
        }
        if let Some(text_id) = focused_text {
            if !self.handle_panel_text_edit_keys(ctx, text_id)
                && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
            {
                clear_egui_focus(ctx);
                ctx.request_repaint();
            }
            return;
        }

        let Some(panel) = self.state.tiles.focused() else {
            return;
        };
        if panel == Panel::Search && self.handle_type_to_search(ctx) {
            return;
        }
        match panel {
            Panel::Search => self.handle_search_panel_keys(ctx, table),
            Panel::Tree => self.handle_disk_tree_keys(ctx, table),
            Panel::Map => self.handle_treemap_keys(ctx, table),
            Panel::Extensions => self.handle_extensions_keys(ctx, table),
            Panel::Events => self.handle_events_keys(ctx, table),
            Panel::Inspector | Panel::Volumes | Panel::Server => {
                self.handle_control_panel_keys(ctx, panel);
            }
            Panel::Transfers => {
                let _ = consume_tab(ctx);
            }
        }
    }

    fn handle_global_pane_keys(&mut self, ctx: &Context, table: &[crate::commands::Spec]) -> bool {
        let search_id = ctx.data(|d| d.get_temp::<Id>(Id::new(SEARCH_INPUT_ID_KEY)));
        let focused_text = ctx.memory(egui::Memory::focused);
        let search_focused = search_id.is_some() && focused_text == search_id;
        let text_is_non_empty = focused_text.is_some()
            && (!search_focused || !self.files.model.filter.state.text.is_empty());

        let mut action = None;
        for (cmd, global, allow_repeat) in PANE_NAV_BINDINGS {
            let Some(binding) = crate::commands::spec_for(table, cmd).and_then(|s| s.binding)
            else {
                continue;
            };
            if text_is_non_empty && binding.is_option_horiz_arrow() {
                continue;
            }
            if crate::commands::consume_command(ctx, table, cmd, allow_repeat) {
                action = Some(global);
                break;
            }
        }
        if action.is_none() {
            // Preserve `Ctrl+Option+Left/Right` as a non-conflicting fallback inside non-empty
            // text fields when FocusPaneLeft/Right use their default `Option+Left/Right`.
            action = ctx.input_mut(|i| {
                let ctrl_alt = Modifiers::CTRL | Modifiers::ALT;
                for (key, dir) in [
                    (Key::ArrowLeft, NavDir::Left),
                    (Key::ArrowRight, NavDir::Right),
                ] {
                    if i.consume_key(ctrl_alt, key) {
                        return Some(GlobalKey::FocusDir(dir));
                    }
                }
                None
            });
        }
        let Some(act) = action else {
            return false;
        };
        match act {
            GlobalKey::TabPrev => {
                if self.state.tiles.cycle_tab(true).is_some() {
                    self.on_pane_switched(ctx);
                }
            }
            GlobalKey::TabNext => {
                if self.state.tiles.cycle_tab(false).is_some() {
                    self.on_pane_switched(ctx);
                }
            }
            GlobalKey::FocusDir(dir) => {
                c::set_keyboard_focus_visible(ctx, true);
                if self.state.tiles.focus_direction(dir).is_some() {
                    self.on_pane_switched(ctx);
                }
                ctx.request_repaint();
            }
            GlobalKey::CyclePane(rev) => {
                c::set_keyboard_focus_visible(ctx, true);
                if self.state.tiles.cycle_focus(rev).is_some() {
                    self.on_pane_switched(ctx);
                }
                ctx.request_repaint();
            }
            GlobalKey::Resize(dir) => {
                c::set_keyboard_focus_visible(ctx, true);
                if self.state.tiles.resize_focused(dir, 0.04) {
                    ctx.request_repaint();
                }
            }
        }
        true
    }

    fn on_pane_switched(&mut self, ctx: &Context) {
        clear_egui_focus(ctx);
        if matches!(
            self.files.model.input_focus,
            InputFocus::Focus | InputFocus::FocusEnd
        ) {
            self.files.model.input_focus = InputFocus::Blur;
        }
        self.nav.tree = TreeFocus::List;
        self.nav.search = SearchFocus::Results;
        self.nav.events = EventsFocus::List;
        self.nav.extensions = ExtensionsFocus::List;
        self.nav.scroll_to_control = true;
        clear_list_accel(ctx);
        c::set_keyboard_focus_visible(ctx, true);
        ctx.request_repaint();
    }

    /// Type-to-search: typing printable characters or CJK IME anywhere inside the Search panel
    /// (both Results and filter pills) immediately focuses the search box and appends text
    /// while preserving `Space` for Quick Look / pill activation.
    fn handle_type_to_search(&mut self, ctx: &Context) -> bool {
        let (typed, ime_preedit) = ctx.input_mut(|i| {
            if i.modifiers.command || i.modifiers.ctrl || i.modifiers.alt {
                return (String::new(), false);
            }
            let mut text = String::new();
            let mut preedit = false;
            i.events.retain(|ev| match ev {
                Event::Text(s)
                    if !s.is_empty() && !s.chars().all(|ch| ch.is_control() || ch == ' ') =>
                {
                    text.push_str(s);
                    false
                }
                Event::Ime(egui::ImeEvent::Commit(s)) if !s.is_empty() => {
                    text.push_str(s);
                    false
                }
                Event::Ime(egui::ImeEvent::Preedit(s)) if !s.is_empty() => {
                    preedit = true;
                    true
                }
                _ => true,
            });
            if !text.is_empty() || preedit {
                // Consume bare `/` key alongside typed text so Command::FocusSearch's alternate
                // binding does not overwrite FocusEnd with Focus (select-all) on the same frame.
                i.events.retain(|ev| {
                    !matches!(
                        ev,
                        Event::Key {
                            key: Key::Slash,
                            modifiers,
                            pressed: true,
                            ..
                        } if !modifiers.command && !modifiers.ctrl && !modifiers.alt
                    )
                });
            }
            (text, preedit)
        });
        if typed.is_empty() && !ime_preedit {
            return false;
        }
        if !typed.is_empty() {
            let mut next = self.files.model.filter.state.text.clone();
            next.push_str(&typed);
            self.dispatch(ctx, Action::Browse(Op::Text(next)));
        }
        self.files.model.input_focus = InputFocus::FocusEnd;
        self.nav.search = SearchFocus::Input;
        ctx.request_repaint();
        true
    }
}

pub(super) const ARROWS: [(Key, NavDir); 4] = [
    (Key::ArrowUp, NavDir::Up),
    (Key::ArrowDown, NavDir::Down),
    (Key::ArrowLeft, NavDir::Left),
    (Key::ArrowRight, NavDir::Right),
];

#[derive(Clone, Copy)]
enum GlobalKey {
    TabPrev,
    TabNext,
    FocusDir(NavDir),
    CyclePane(bool),
    Resize(NavDir),
}

const PANE_NAV_BINDINGS: [(Command, GlobalKey, bool); 12] = [
    (Command::ResizePaneUp, GlobalKey::Resize(NavDir::Up), true),
    (
        Command::ResizePaneDown,
        GlobalKey::Resize(NavDir::Down),
        true,
    ),
    (
        Command::ResizePaneLeft,
        GlobalKey::Resize(NavDir::Left),
        true,
    ),
    (
        Command::ResizePaneRight,
        GlobalKey::Resize(NavDir::Right),
        true,
    ),
    (Command::FocusPaneUp, GlobalKey::FocusDir(NavDir::Up), false),
    (
        Command::FocusPaneDown,
        GlobalKey::FocusDir(NavDir::Down),
        false,
    ),
    (
        Command::FocusPaneLeft,
        GlobalKey::FocusDir(NavDir::Left),
        false,
    ),
    (
        Command::FocusPaneRight,
        GlobalKey::FocusDir(NavDir::Right),
        false,
    ),
    (Command::NextPane, GlobalKey::CyclePane(false), false),
    (Command::PrevPane, GlobalKey::CyclePane(true), false),
    (Command::PrevTab, GlobalKey::TabPrev, false),
    (Command::NextTab, GlobalKey::TabNext, false),
];

pub(super) fn clear_egui_focus(ctx: &Context) {
    ctx.memory_mut(|m| {
        m.move_focus(egui::FocusDirection::None);
        if let Some(id) = m.focused() {
            m.surrender_focus(id);
        }
    });
}

pub(super) fn consume_tab(ctx: &Context) -> Option<bool> {
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Tab) {
            Some(false)
        } else if i.consume_key(Modifiers::SHIFT, Key::Tab) {
            Some(true)
        } else {
            None
        }
    })
}
