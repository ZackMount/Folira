use crate::app::navigation::pick_control_neighbor;
use egui::{Context, Event, Id, Key, Modifiers, Rect, Ui};
use ui_kit::{components as c, tiles::NavDir};

/// Focus zone inside the Denied Events auxiliary window.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DenialsZone {
    Chips(usize),
    Search,
    #[default]
    List,
    Detail(usize),
    Footer(usize),
}

/// Global keyboard command handled at the Denied Events window level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavCommand {
    Close,
    FocusSearch,
    CopySelected,
    RevealSelected,
    RescanVolume,
}

#[derive(Default)]
struct NavSnapshot {
    chips: Vec<Rect>,
    has_search: bool,
    has_list: bool,
    detail_count: usize,
    footer: Vec<(usize, Rect)>,
}

impl NavSnapshot {
    fn clear(&mut self) {
        self.chips.clear();
        self.has_search = false;
        self.has_list = false;
        self.detail_count = 0;
        self.footer.clear();
    }
}

#[derive(Default)]
pub(super) struct DenialsNav {
    pub zone: DenialsZone,
    pub activate: bool,
    pub request_search_focus: bool,
    prev: NavSnapshot,
    cur: NavSnapshot,
}

impl DenialsNav {
    pub(super) fn reset(&mut self) {
        self.zone = DenialsZone::List;
        self.activate = false;
        self.request_search_focus = false;
        self.prev.clear();
        self.cur.clear();
    }

    /// Process window-level keyboard navigation before widgets paint.
    pub(super) fn begin_frame(&mut self, ctx: &Context, query: &mut String) -> Option<NavCommand> {
        self.cur.clear();
        self.activate = false;
        self.request_search_focus = false;

        let clicked_any = ctx.input(|i| {
            i.events
                .iter()
                .any(|ev| matches!(ev, Event::PointerButton { pressed: true, .. }))
        });
        if clicked_any {
            c::set_keyboard_focus_visible(ctx, false);
        }

        // Disarm egui's built-in non-text Tab/Arrow traversal so our deterministic zone model
        // never fights egui's internal button focus state (matching Preferences `PrefsNav`).
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if let Some(id) = ctx.memory(egui::Memory::focused)
            && !c::is_text_input_id(ctx, id)
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }

        let (cmd_w, cmd_f) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::W),
                i.consume_key(Modifiers::COMMAND, Key::F),
            )
        });
        if cmd_w {
            return Some(NavCommand::Close);
        }
        if cmd_f && self.prev.has_search {
            self.zone = DenialsZone::Search;
            self.request_search_focus = true;
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return Some(NavCommand::FocusSearch);
        }

        if egui::Popup::is_any_open(ctx) {
            return None;
        }

        if let Some(text_id) = ctx
            .memory(egui::Memory::focused)
            .filter(|&id| c::is_text_input_id(ctx, id))
        {
            return self.handle_search_text_keys(ctx, text_id, query);
        }

        let (cmd_c, cmd_r, cmd_o) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::C),
                i.consume_key(Modifiers::COMMAND, Key::R),
                i.consume_key(Modifiers::COMMAND, Key::O)
                    || i.consume_key(Modifiers::COMMAND, Key::Enter),
            )
        });
        if cmd_c && self.prev.has_list {
            return Some(NavCommand::CopySelected);
        }
        if cmd_r {
            return Some(NavCommand::RescanVolume);
        }
        if cmd_o && self.prev.has_list {
            return Some(NavCommand::RevealSelected);
        }

        self.handle_zone_keys(ctx)
    }

    pub(super) fn end_frame(&mut self) {
        self.cur
            .footer
            .sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
        self.prev = std::mem::take(&mut self.cur);

        // Clamp zone if a dynamic section appeared or disappeared this frame.
        if !self.is_zone_valid(self.zone) {
            self.zone = self.default_valid_zone();
        }
    }

    pub(super) fn mark_search_present(&mut self) {
        self.cur.has_search = true;
    }

    pub(super) fn mark_list_present(&mut self) {
        self.cur.has_list = true;
    }

    pub(super) fn chip_slot(&mut self, ui: &Ui, rect: Rect, radius: f32) -> bool {
        let idx = self.cur.chips.len();
        self.cur.chips.push(rect);
        let focused = self.zone == DenialsZone::Chips(idx);
        c::paint_focus_ring_if(ui, rect, radius, focused);
        focused && self.activate
    }

    pub(super) fn detail_slot(&mut self, ui: &Ui, slot: usize, rect: Rect, radius: f32) -> bool {
        self.cur.detail_count = self.cur.detail_count.max(slot + 1);
        let focused = self.zone == DenialsZone::Detail(slot);
        c::paint_focus_ring_if(ui, rect, radius, focused);
        focused && self.activate
    }

    pub(super) fn footer_slot(&mut self, ui: &Ui, slot: usize, rect: Rect, radius: f32) -> bool {
        self.cur.footer.push((slot, rect));
        let focused = self.zone == DenialsZone::Footer(slot);
        c::paint_focus_ring_if(ui, rect, radius, focused);
        focused && self.activate
    }

    fn is_zone_valid(&self, zone: DenialsZone) -> bool {
        match zone {
            DenialsZone::Chips(i) => i < self.prev.chips.len(),
            DenialsZone::Search => self.prev.has_search,
            DenialsZone::List => self.prev.has_list,
            DenialsZone::Detail(i) => i < self.prev.detail_count,
            DenialsZone::Footer(id) => self.prev.footer.iter().any(|(s, _)| *s == id),
        }
    }

    fn default_valid_zone(&self) -> DenialsZone {
        if self.prev.has_list {
            DenialsZone::List
        } else if self.prev.has_search {
            DenialsZone::Search
        } else if !self.prev.chips.is_empty() {
            DenialsZone::Chips(0)
        } else if let Some(&(slot, _)) = self.prev.footer.first() {
            DenialsZone::Footer(slot)
        } else {
            DenialsZone::List
        }
    }

    fn ordered_zones(&self) -> Vec<DenialsZone> {
        let mut out = Vec::with_capacity(
            self.prev.chips.len() + 2 + self.prev.detail_count + self.prev.footer.len(),
        );
        for i in 0..self.prev.chips.len() {
            out.push(DenialsZone::Chips(i));
        }
        if self.prev.has_search {
            out.push(DenialsZone::Search);
        }
        if self.prev.has_list {
            out.push(DenialsZone::List);
        }
        for i in 0..self.prev.detail_count {
            out.push(DenialsZone::Detail(i));
        }
        for &(slot, _) in &self.prev.footer {
            out.push(DenialsZone::Footer(slot));
        }
        out
    }

    fn step_tab(&mut self, ctx: &Context, reverse: bool) {
        let order = self.ordered_zones();
        if order.is_empty() {
            return;
        }
        let next = if let Some(pos) = order.iter().position(|&z| z == self.zone) {
            if reverse {
                order[(pos + order.len() - 1) % order.len()]
            } else {
                order[(pos + 1) % order.len()]
            }
        } else if reverse {
            *order.last().expect("non-empty")
        } else {
            order[0]
        };
        self.focus_zone(ctx, next);
    }

    fn focus_zone(&mut self, ctx: &Context, target: DenialsZone) {
        self.zone = target;
        if target == DenialsZone::Search {
            self.request_search_focus = true;
        }
        c::set_keyboard_focus_visible(ctx, true);
        ctx.request_repaint();
    }

    fn handle_search_text_keys(
        &mut self,
        ctx: &Context,
        text_id: Id,
        query: &mut String,
    ) -> Option<NavCommand> {
        let (tab, shift_tab, esc, down, up, enter) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter),
            )
        });
        if !(tab || shift_tab || esc || down || up || enter) {
            self.zone = DenialsZone::Search;
            return None;
        }
        if esc && !query.is_empty() {
            query.clear();
            ctx.request_repaint();
            return None;
        }
        ctx.memory_mut(|m| m.surrender_focus(text_id));
        if tab || shift_tab {
            self.zone = DenialsZone::Search;
            self.step_tab(ctx, shift_tab);
        } else if up && !self.prev.chips.is_empty() {
            self.focus_zone(ctx, DenialsZone::Chips(0));
        } else if self.prev.has_list {
            self.focus_zone(ctx, DenialsZone::List);
        } else if esc {
            return Some(NavCommand::Close);
        } else if let Some(&(slot, _)) = self.prev.footer.first() {
            self.focus_zone(ctx, DenialsZone::Footer(slot));
        }
        None
    }

    fn handle_zone_keys(&mut self, ctx: &Context) -> Option<NavCommand> {
        let (tab, shift_tab, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if tab || shift_tab {
            self.step_tab(ctx, shift_tab);
            return None;
        }
        if esc {
            return self.handle_escape(ctx);
        }
        match self.zone {
            DenialsZone::Chips(idx) => self.handle_chip_keys(ctx, idx),
            DenialsZone::Search => {
                let activate = ctx.input_mut(|i| {
                    i.consume_key(Modifiers::NONE, Key::Enter)
                        || i.consume_key(Modifiers::NONE, Key::Space)
                });
                let down = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                let up = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                if activate {
                    self.focus_zone(ctx, DenialsZone::Search);
                } else if down && self.prev.has_list {
                    self.focus_zone(ctx, DenialsZone::List);
                } else if up && !self.prev.chips.is_empty() {
                    self.focus_zone(ctx, DenialsZone::Chips(0));
                }
                None
            }
            DenialsZone::List => {
                let enter = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                if enter && self.prev.has_list {
                    return Some(NavCommand::RevealSelected);
                }
                None
            }
            DenialsZone::Detail(idx) => {
                self.handle_detail_keys(ctx, idx);
                None
            }
            DenialsZone::Footer(slot) => {
                self.handle_footer_keys(ctx, slot);
                None
            }
        }
    }

    fn handle_escape(&mut self, ctx: &Context) -> Option<NavCommand> {
        if self.zone != DenialsZone::List && self.prev.has_list {
            self.focus_zone(ctx, DenialsZone::List);
            return None;
        }
        Some(NavCommand::Close)
    }

    fn handle_chip_keys(&mut self, ctx: &Context, idx: usize) -> Option<NavCommand> {
        let (left, right, up, down, activate) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
            )
        });
        if activate {
            self.activate = true;
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return None;
        }
        let dir = if left {
            Some(NavDir::Left)
        } else if right {
            Some(NavDir::Right)
        } else if up {
            Some(NavDir::Up)
        } else if down {
            Some(NavDir::Down)
        } else {
            None
        }?;
        let count = self.prev.chips.len();
        if count > 0 {
            let cur = idx.min(count - 1);
            if let Some(next) = pick_control_neighbor(&self.prev.chips, cur, dir) {
                self.focus_zone(ctx, DenialsZone::Chips(next));
                return None;
            }
            if dir == NavDir::Left && cur > 0 {
                self.focus_zone(ctx, DenialsZone::Chips(cur - 1));
                return None;
            }
            if dir == NavDir::Right && cur + 1 < count {
                self.focus_zone(ctx, DenialsZone::Chips(cur + 1));
                return None;
            }
        }
        if dir == NavDir::Down {
            if self.prev.has_search {
                self.focus_zone(ctx, DenialsZone::Search);
            } else if self.prev.has_list {
                self.focus_zone(ctx, DenialsZone::List);
            } else if let Some(&(slot, _)) = self.prev.footer.first() {
                self.focus_zone(ctx, DenialsZone::Footer(slot));
            }
        }
        None
    }

    fn handle_detail_keys(&mut self, ctx: &Context, idx: usize) {
        let (left, right, up, down, activate) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
            )
        });
        if activate {
            self.activate = true;
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return;
        }
        if left && idx > 0 {
            self.focus_zone(ctx, DenialsZone::Detail(idx - 1));
        } else if right && idx + 1 < self.prev.detail_count {
            self.focus_zone(ctx, DenialsZone::Detail(idx + 1));
        } else if up && self.prev.has_list {
            self.focus_zone(ctx, DenialsZone::List);
        } else if down && let Some(&(slot, _)) = self.prev.footer.first() {
            self.focus_zone(ctx, DenialsZone::Footer(slot));
        }
    }

    fn handle_footer_keys(&mut self, ctx: &Context, slot: usize) {
        let (left, right, up, activate) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowLeft),
                i.consume_key(Modifiers::NONE, Key::ArrowRight),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter)
                    || i.consume_key(Modifiers::NONE, Key::Space),
            )
        });
        if activate {
            self.activate = true;
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return;
        }
        let pos = self.prev.footer.iter().position(|(s, _)| *s == slot);
        if left
            && let Some(p) = pos
            && p > 0
        {
            self.focus_zone(ctx, DenialsZone::Footer(self.prev.footer[p - 1].0));
        } else if right
            && let Some(p) = pos
            && p + 1 < self.prev.footer.len()
        {
            self.focus_zone(ctx, DenialsZone::Footer(self.prev.footer[p + 1].0));
        } else if up {
            if self.prev.detail_count > 0 {
                self.focus_zone(ctx, DenialsZone::Detail(0));
            } else if self.prev.has_list {
                self.focus_zone(ctx, DenialsZone::List);
            } else if self.prev.has_search {
                self.focus_zone(ctx, DenialsZone::Search);
            } else if !self.prev.chips.is_empty() {
                self.focus_zone(ctx, DenialsZone::Chips(0));
            }
        }
    }
}
