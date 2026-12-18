use super::{
    Page,
    spotlight::{SettingTarget, Spotlight},
};
use crate::app::navigation::pick_control_neighbor;
use egui::{Context, Event, Id, Key, Modifiers, Rect, Response, Ui};
use ui_kit::{components as c, tiles::NavDir};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PrefsZone {
    #[default]
    Sidebar,
    Content(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlotKind {
    Click,
    Segmented,
    Slider,
    TextInput(Id),
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    rect: Rect,
    kind: SlotKind,
}

#[derive(Default)]
pub(super) struct PrefsNav {
    pub zone: PrefsZone,
    pub spotlight: Spotlight,
    prev_slots: Vec<Slot>,
    cur_slots: Vec<Slot>,
    activate: bool,
    adjust: i8,
    scroll_to_focused: bool,
    last_page: Option<Page>,
}

impl PrefsNav {
    /// Wrap a setting row/section and paint the Preferences Spotlight highlight if targeted.
    pub(super) fn spot_row<R>(
        &mut self,
        ui: &mut Ui,
        target: SettingTarget,
        body: impl FnOnce(&mut Ui, &mut Self) -> R,
    ) -> R {
        let mut out = None;
        let resp = ui.scope(|ui| {
            out = Some(body(ui, self));
        });
        self.spotlight.mark(ui, target, resp.response.rect);
        out.expect("spot_row body executed")
    }

    pub(super) fn mark_spotlight(&self, ui: &Ui, target: SettingTarget, rect: Rect) {
        self.spotlight.mark(ui, target, rect);
    }
    pub(super) fn on_page_changed(&mut self, page: Page) {
        if self.last_page != Some(page) {
            self.last_page = Some(page);
            self.prev_slots.clear();
            self.cur_slots.clear();
            if matches!(self.zone, PrefsZone::Content(_)) {
                self.zone = PrefsZone::Content(0);
                self.scroll_to_focused = true;
            }
        }
    }

    #[cfg(test)]
    pub(super) fn focused_rect(&self) -> Option<Rect> {
        let PrefsZone::Content(idx) = self.zone else {
            return None;
        };
        self.prev_slots.get(idx).map(|slot| slot.rect)
    }

    pub(super) fn is_sidebar_focused(&self) -> bool {
        self.zone == PrefsZone::Sidebar
    }

    #[cfg(test)]
    pub(super) fn slot_rects(&self) -> Vec<Rect> {
        self.cur_slots.iter().map(|slot| slot.rect).collect()
    }

    #[cfg(test)]
    pub(super) fn last_slot_rects(&self) -> Vec<Rect> {
        self.prev_slots.iter().map(|slot| slot.rect).collect()
    }

    /// Process Preferences window keyboard events before rendering sidebar and content.
    /// Returns `true` when the Preferences window should close.
    pub(super) fn begin_frame(
        &mut self,
        ctx: &Context,
        page: &mut Page,
        recording: bool,
        has_open_subpanel: bool,
        close_subpanel: impl FnOnce(),
    ) -> bool {
        self.cur_slots.clear();
        self.activate = false;
        self.adjust = 0;
        self.scroll_to_focused = false;
        self.spotlight.begin_frame(ctx);

        let clicked_any = ctx.input(|i| {
            i.events
                .iter()
                .any(|ev| matches!(ev, Event::PointerButton { pressed: true, .. }))
        });
        if clicked_any {
            c::set_keyboard_focus_visible(ctx, false);
        }
        if recording {
            return false;
        }
        // Disarm egui's built-in Tab/Arrow traversal for non-text controls so our deterministic
        // Sidebar <-> Content focus model never fights egui's internal focus state.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if let Some(id) = ctx.memory(egui::Memory::focused)
            && !c::is_text_input_id(ctx, id)
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }

        let (cmd_w, picked_page) = ctx.input_mut(|i| {
            let close = i.consume_key(Modifiers::COMMAND, Key::W);
            let picked = Page::SHORTCUTS
                .into_iter()
                .find_map(|(k, target)| i.consume_key(Modifiers::COMMAND, k).then_some(target));
            (close, picked)
        });
        if cmd_w {
            return true;
        }
        if let Some(target) = picked_page {
            *page = target;
            self.on_page_changed(target);
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return false;
        }

        if egui::Popup::is_any_open(ctx) {
            return false;
        }

        if let Some(text_id) = ctx
            .memory(egui::Memory::focused)
            .filter(|&id| c::is_text_input_id(ctx, id))
        {
            self.handle_text_focus_keys(ctx, text_id);
            return false;
        }

        self.on_page_changed(*page);
        if *page == Page::Mcp
            && has_open_subpanel
            && self.is_sidebar_focused()
            && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
        {
            close_subpanel();
            ctx.request_repaint();
            return false;
        }
        match self.zone {
            PrefsZone::Sidebar => self.handle_sidebar_keys(ctx, page),
            PrefsZone::Content(idx) => {
                self.handle_content_keys(ctx, idx, has_open_subpanel, close_subpanel);
                false
            }
        }
    }

    pub(super) fn end_frame(&mut self) {
        self.spotlight.end_frame();
        self.prev_slots = std::mem::take(&mut self.cur_slots);
        if let PrefsZone::Content(idx) = self.zone {
            if self.prev_slots.is_empty() {
                self.zone = PrefsZone::Sidebar;
            } else if idx >= self.prev_slots.len() {
                self.zone = PrefsZone::Content(self.prev_slots.len() - 1);
            }
        }
    }

    fn handle_text_focus_keys(&mut self, ctx: &Context, text_id: Id) {
        let (tab, shift_tab, esc) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::Tab),
                i.consume_key(Modifiers::SHIFT, Key::Tab),
                i.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        if !(tab || shift_tab || esc) {
            return;
        }
        ctx.memory_mut(|m| m.surrender_focus(text_id));
        c::set_keyboard_focus_visible(ctx, true);
        let cur = self
            .prev_slots
            .iter()
            .position(|s| s.kind == SlotKind::TextInput(text_id));
        let count = self.prev_slots.len();
        if let Some(i) = cur
            && count > 0
        {
            self.zone = if tab {
                if i + 1 < count {
                    PrefsZone::Content(i + 1)
                } else {
                    PrefsZone::Sidebar
                }
            } else if shift_tab {
                if i > 0 {
                    PrefsZone::Content(i - 1)
                } else {
                    PrefsZone::Sidebar
                }
            } else {
                PrefsZone::Content(i)
            };
            self.scroll_to_focused = true;
        }
        ctx.request_repaint();
    }

    fn handle_sidebar_keys(&mut self, ctx: &Context, page: &mut Page) -> bool {
        match c::sidebar_keys(ctx, &Page::ALL, *page) {
            Some(c::SidebarAction::Close) => return true,
            Some(c::SidebarAction::Select(next)) => {
                *page = next;
                self.on_page_changed(next);
            }
            Some(c::SidebarAction::Content { last }) => {
                let target = if last {
                    self.prev_slots.len().saturating_sub(1)
                } else {
                    0
                };
                self.zone = PrefsZone::Content(target);
                self.scroll_to_focused = true;
            }
            None => {}
        }
        false
    }

    fn handle_content_keys(
        &mut self,
        ctx: &Context,
        idx: usize,
        has_open_subpanel: bool,
        close_subpanel: impl FnOnce(),
    ) {
        let count = self.prev_slots.len();
        if count == 0 {
            self.zone = PrefsZone::Sidebar;
            return;
        }
        let cur = idx.min(count - 1);
        let kind = self.prev_slots[cur].kind;
        let Some(action) = read_content_key(ctx, kind) else {
            return;
        };
        match action {
            ContentKey::Esc => {
                c::set_keyboard_focus_visible(ctx, true);
                if has_open_subpanel {
                    close_subpanel();
                } else {
                    self.zone = PrefsZone::Sidebar;
                }
                ctx.request_repaint();
            }
            ContentKey::Tab(reverse) => {
                c::set_keyboard_focus_visible(ctx, true);
                self.zone = if reverse {
                    if cur > 0 {
                        PrefsZone::Content(cur - 1)
                    } else {
                        PrefsZone::Sidebar
                    }
                } else if cur + 1 < count {
                    PrefsZone::Content(cur + 1)
                } else {
                    PrefsZone::Sidebar
                };
                self.scroll_to_focused = true;
                ctx.request_repaint();
            }
            ContentKey::Adjust(adj) => {
                c::set_keyboard_focus_visible(ctx, true);
                self.adjust = adj;
                ctx.request_repaint();
            }
            ContentKey::Arrow(dir) => {
                let rects: Vec<Rect> = self.prev_slots.iter().map(|s| s.rect).collect();
                c::set_keyboard_focus_visible(ctx, true);
                if dir == NavDir::Left && !has_same_row_left(&rects, cur) {
                    self.zone = PrefsZone::Sidebar;
                } else if let Some(next) = pick_control_neighbor(&rects, cur, dir) {
                    self.zone = PrefsZone::Content(next);
                    self.scroll_to_focused = true;
                }
                ctx.request_repaint();
            }
            ContentKey::Activate => {
                c::set_keyboard_focus_visible(ctx, true);
                self.activate = true;
                ctx.request_repaint();
            }
        }
    }

    fn register(&mut self, ui: &Ui, rect: Rect, kind: SlotKind, radius: f32) -> bool {
        if !ui.is_enabled() {
            return false;
        }
        let idx = self.cur_slots.len();
        self.cur_slots.push(Slot { rect, kind });
        if self.last_page == Some(Page::Mcp)
            && ui.rect_contains_pointer(rect)
            && ui.input(|i| i.pointer.primary_pressed())
        {
            self.zone = PrefsZone::Content(idx);
        }
        let focused = self.zone == PrefsZone::Content(idx);
        if focused {
            let text_active =
                matches!(kind, SlotKind::TextInput(id) if ui.memory(|m| m.has_focus(id)));
            if !text_active {
                c::paint_focus_ring_if(ui, rect, radius, true);
            }
            if self.scroll_to_focused {
                ui.scroll_to_rect(rect.expand(16.), None);
            }
        }
        focused
    }

    pub(super) fn click(&mut self, ui: &Ui, rect: Rect, radius: f32) -> bool {
        let focused = self.register(ui, rect, SlotKind::Click, radius);
        focused && self.activate
    }

    pub(super) fn click_res(&mut self, ui: &Ui, res: &Response, radius: f32) -> bool {
        if !ui.is_enabled() || !res.enabled() {
            return false;
        }
        self.click(ui, res.rect, radius) || res.clicked()
    }

    pub(super) fn clear_activation(&mut self) {
        self.activate = false;
        self.adjust = 0;
    }

    pub(super) fn focus_next(&mut self) {
        self.zone = PrefsZone::Content(self.cur_slots.len());
        self.clear_activation();
        self.scroll_to_focused = true;
    }

    pub(super) fn switch_slot(&mut self, ui: &mut Ui, on: &mut bool, tip: &str) -> bool {
        let res = c::tooltip(c::switch(ui, on, ""), tip);
        let kb = self.click(ui, res.rect, 9.);
        if kb {
            *on = !*on;
        }
        res.changed() || kb
    }

    pub(super) fn checkbox_slot(&mut self, ui: &mut Ui, on: &mut bool, label: &str) -> bool {
        let res = c::checkbox(ui, on, label);
        let kb = self.click(ui, res.rect, 5.);
        if kb {
            *on = !*on;
        }
        res.changed() || kb
    }

    pub(super) fn segmented_slot<T: Copy + PartialEq>(
        &mut self,
        ui: &mut Ui,
        current: &mut T,
        options: &[(T, &str)],
    ) -> bool {
        let scope = ui.scope(|ui| c::segmented(ui, current, options));
        self.segmented_keys(ui, &scope, current, options)
    }

    pub(super) fn responsive_segments<T: Copy + PartialEq>(
        &mut self,
        ui: &mut Ui,
        current: &mut T,
        options: &[(T, &str)],
    ) -> bool {
        let width = ui.available_width();
        let scope = ui.scope(|ui| c::segmented_or_menu(ui, "options", current, options, width));
        self.segmented_keys(ui, &scope, current, options)
    }

    fn segmented_keys<T: Copy + PartialEq>(
        &mut self,
        ui: &Ui,
        scope: &egui::InnerResponse<bool>,
        current: &mut T,
        options: &[(T, &str)],
    ) -> bool {
        let mut changed = scope.inner;
        let focused = self.register(ui, scope.response.rect, SlotKind::Segmented, 10.);
        if focused && !options.is_empty() {
            let idx = options.iter().position(|(v, _)| v == current).unwrap_or(0);
            let next = if self.adjust < 0 {
                Some(idx.saturating_sub(1))
            } else if self.adjust > 0 {
                Some((idx + 1).min(options.len() - 1))
            } else if self.activate {
                Some((idx + 1) % options.len())
            } else {
                None
            };
            if let Some(n) = next
                && options[n].0 != *current
            {
                *current = options[n].0;
                changed = true;
            }
        }
        changed
    }

    pub(super) fn slider_slot(
        &mut self,
        ui: &mut Ui,
        value: &mut f32,
        range: std::ops::RangeInclusive<f32>,
        unit: c::Unit,
    ) {
        let rect = c::setting_slider(ui, value, range.clone(), unit);
        let focused = self.register(ui, rect, SlotKind::Slider, ui_kit::tokens::Radius::CONTROL);
        if focused && self.adjust != 0 {
            unit.step_value(value, range, self.adjust);
        }
    }

    pub(super) fn text_slot(&mut self, ui: &Ui, res: &Response, radius: f32) {
        let frame_rect = c::text_input_frame_rect(ui.ctx(), res.id).unwrap_or(res.rect);
        let focused = self.register(ui, frame_rect, SlotKind::TextInput(res.id), radius);
        if focused && self.activate {
            res.request_focus();
        }
    }
}

#[derive(Clone, Copy)]
enum ContentKey {
    Esc,
    Tab(bool),
    Adjust(i8),
    Arrow(NavDir),
    Activate,
}

fn read_content_key(ctx: &Context, kind: SlotKind) -> Option<ContentKey> {
    ctx.input_mut(|i| {
        if i.consume_key(Modifiers::NONE, Key::Escape) {
            return Some(ContentKey::Esc);
        }
        if i.consume_key(Modifiers::NONE, Key::Tab) {
            return Some(ContentKey::Tab(false));
        }
        if i.consume_key(Modifiers::SHIFT, Key::Tab) {
            return Some(ContentKey::Tab(true));
        }
        if kind == SlotKind::Slider {
            for (mods, key, adj) in [
                (Modifiers::NONE, Key::Home, i8::MIN),
                (Modifiers::NONE, Key::End, i8::MAX),
                (Modifiers::SHIFT, Key::ArrowLeft, -5),
                (Modifiers::SHIFT, Key::ArrowRight, 5),
                (Modifiers::NONE, Key::ArrowLeft, -1),
                (Modifiers::NONE, Key::ArrowRight, 1),
            ] {
                if i.consume_key(mods, key) {
                    return Some(ContentKey::Adjust(adj));
                }
            }
        } else if kind == SlotKind::Segmented {
            if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                return Some(ContentKey::Adjust(-1));
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                return Some(ContentKey::Adjust(1));
            }
        }
        for (key, dir) in [
            (Key::ArrowUp, NavDir::Up),
            (Key::ArrowDown, NavDir::Down),
            (Key::ArrowLeft, NavDir::Left),
            (Key::ArrowRight, NavDir::Right),
        ] {
            if i.consume_key(Modifiers::NONE, key) {
                return Some(ContentKey::Arrow(dir));
            }
        }
        if i.consume_key(Modifiers::NONE, Key::Enter) || i.consume_key(Modifiers::NONE, Key::Space)
        {
            return Some(ContentKey::Activate);
        }
        None
    })
}

fn has_same_row_left(rects: &[Rect], cur: usize) -> bool {
    let r = rects[cur];
    rects.iter().enumerate().any(|(i, cand)| {
        i != cur
            && (r.bottom().min(cand.bottom()) - r.top().max(cand.top())) > 2.0
            && cand.center().x < r.center().x - 1.0
    })
}
