use super::PermissionTab;
use egui::{Context, Event, Key, Modifiers, Rect, Response, Ui};
use ui_kit::components::{ControlKey, ControlKind as SlotKind, pick_control_neighbor};
use ui_kit::{components as c, theme::Radius, tiles::NavDir};

#[derive(Clone, Copy, Debug)]
struct Slot {
    reg_id: usize,
    rect: Rect,
    kind: SlotKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum GuideNavCommand {
    Close,
    Escape,
    Probe,
}

#[derive(Default)]
pub(super) struct GuideNav {
    focus_idx: usize,
    active_reg_id: Option<usize>,
    prev_order: Vec<Slot>,
    cur_slots: Vec<Slot>,
    section_start: usize,
    activate: bool,
    adjust: i8,
    scroll_to_focused: bool,
    viewport_height: f32,
    last_tab: Option<PermissionTab>,
}

impl GuideNav {
    pub(super) fn reset(&mut self) {
        self.focus_idx = 0;
        self.active_reg_id = None;
        self.prev_order.clear();
        self.cur_slots.clear();
        self.section_start = 0;
        self.activate = false;
        self.adjust = 0;
        self.scroll_to_focused = false;
        self.viewport_height = 0.;
        self.last_tab = None;
    }

    pub(super) fn begin_frame(
        &mut self,
        ctx: &Context,
        tab: &mut PermissionTab,
        granted: bool,
        busy: bool,
    ) -> Option<GuideNavCommand> {
        self.cur_slots.clear();
        self.section_start = 0;
        self.activate = false;
        self.adjust = 0;
        let clicked_any = ctx.input(|i| {
            i.events
                .iter()
                .any(|ev| matches!(ev, Event::PointerButton { pressed: true, .. }))
        });
        if clicked_any {
            c::set_keyboard_focus_visible(ctx, false);
        }
        // Tab can arrive while the native sheet is still shrinking. A
        // previously visible button may then end up behind the footer.
        let height = ctx.content_rect().height();
        self.scroll_to_focused = height < self.viewport_height && c::keyboard_focus_visible(ctx);
        self.viewport_height = height;

        // Disarm egui's native button focus traversal so Tab/Arrows never fight our slot model.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if let Some(id) = ctx.memory(egui::Memory::focused)
            && !c::is_text_input_id(ctx, id)
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }

        if egui::Popup::is_any_open(ctx) {
            self.sync_active_reg();
            return None;
        }
        let (close, escape, probe, picked) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND, Key::W),
                i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::COMMAND, Key::R),
                crate::commands::take_page(i, &[PermissionTab::FullDisk, PermissionTab::Scoped]),
            )
        });
        if close {
            return Some(GuideNavCommand::Close);
        }
        if escape {
            return Some(GuideNavCommand::Escape);
        }
        if probe {
            return Some(GuideNavCommand::Probe);
        }
        if !granted
            && !busy
            && let Some(next) = picked
        {
            if *tab != next {
                *tab = next;
                self.on_tab_changed(next);
            }
            c::set_keyboard_focus_visible(ctx, true);
            ctx.request_repaint();
            return None;
        }

        if self.last_tab != Some(*tab) {
            self.on_tab_changed(*tab);
        }

        self.handle_keys(ctx);
        self.sync_active_reg();
        None
    }

    pub(super) fn end_section(&mut self) {
        // Scroll content can pass behind a fixed header or footer. Its screen
        // position must never reorder those controls in the Tab sequence.
        let mut slots = &mut self.cur_slots[self.section_start..];
        slots.sort_by(|a, b| a.rect.center().y.total_cmp(&b.rect.center().y));
        // Pairwise proximity isn't transitive. Anchor each row before sorting X.
        while let Some(first) = slots.first() {
            let bottom = first.rect.center().y + 14.;
            let len = 1 + slots[1..].partition_point(|slot| slot.rect.center().y <= bottom);
            let (row, rest) = slots.split_at_mut(len);
            row.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
            slots = rest;
        }
        self.section_start = self.cur_slots.len();
    }

    pub(super) fn end_frame(&mut self) {
        self.end_section();
        std::mem::swap(&mut self.prev_order, &mut self.cur_slots);
        if self.prev_order.is_empty() {
            self.focus_idx = 0;
        } else {
            self.focus_idx = self.focus_idx.min(self.prev_order.len() - 1);
        }
    }

    #[cfg(test)]
    pub(super) fn focused_visual_index(&self) -> usize {
        self.focus_idx
    }

    #[cfg(test)]
    pub(super) fn slot_rects(&self) -> impl Iterator<Item = Rect> + '_ {
        self.prev_order.iter().map(|s| s.rect)
    }

    #[cfg(test)]
    pub(super) fn slot_count(&self) -> usize {
        self.prev_order.len()
    }

    pub(super) fn on_tab_changed(&mut self, tab: PermissionTab) {
        self.last_tab = Some(tab);
        self.focus_idx = 0;
        self.prev_order.clear();
        self.active_reg_id = Some(0);
    }

    fn sync_active_reg(&mut self) {
        self.active_reg_id = if self.prev_order.is_empty() {
            Some(0)
        } else {
            let cur = self.focus_idx.min(self.prev_order.len() - 1);
            self.focus_idx = cur;
            Some(self.prev_order[cur].reg_id)
        };
    }

    fn handle_keys(&mut self, ctx: &Context) {
        let count = self.prev_order.len();
        if count == 0 {
            return;
        }
        let cur = self.focus_idx.min(count - 1);
        let kind = self.prev_order[cur].kind;
        let Some(action) = c::control_key(ctx, kind) else {
            return;
        };
        c::set_keyboard_focus_visible(ctx, true);
        match action {
            ControlKey::Esc => return,
            ControlKey::Tab(reverse) => {
                self.focus_idx = if reverse {
                    (cur + count - 1) % count
                } else {
                    (cur + 1) % count
                };
                self.scroll_to_focused = true;
            }
            ControlKey::Adjust(adj) => {
                self.adjust = adj;
            }
            ControlKey::Arrow(dir) => {
                let rects: Vec<Rect> = self.prev_order.iter().map(|s| s.rect).collect();
                if let Some(next) = pick_control_neighbor(&rects, cur, dir) {
                    self.focus_idx = next;
                    self.scroll_to_focused = true;
                } else if dir == NavDir::Left && cur > 0 {
                    self.focus_idx = cur - 1;
                    self.scroll_to_focused = true;
                } else if dir == NavDir::Right && cur + 1 < count {
                    self.focus_idx = cur + 1;
                    self.scroll_to_focused = true;
                }
            }
            ControlKey::Activate => {
                self.activate = true;
            }
        }
        ctx.request_repaint();
    }

    fn register(&mut self, ui: &Ui, rect: Rect, kind: SlotKind, radius: f32) -> bool {
        if !ui.is_enabled() {
            return false;
        }
        let reg_id = self.cur_slots.len();
        self.cur_slots.push(Slot { reg_id, rect, kind });
        let focused = self.active_reg_id == Some(reg_id);
        if focused {
            c::paint_focus_ring_if(ui, rect, radius, true);
            if self.scroll_to_focused {
                ui.scroll_to_rect(rect.expand(16.), None);
            }
        }
        focused
    }

    pub(super) fn click_res(&mut self, ui: &Ui, res: &Response, radius: f32) -> bool {
        if !res.enabled() {
            return false;
        }
        let focused = self.register(ui, res.rect, SlotKind::Click, radius);
        res.clicked() || (focused && self.activate)
    }

    pub(super) fn drag_card_slot(&mut self, ui: &Ui, res: &Response) -> bool {
        let focused = self.register(ui, res.rect, SlotKind::Click, Radius::CARD);
        focused && self.activate
    }

    pub(super) fn checkbox_slot(&mut self, ui: &mut Ui, on: &mut bool, label: &str) -> Response {
        let res = c::checkbox(ui, on, label);
        let focused = self.register(ui, res.rect, SlotKind::Click, 5.);
        if focused && self.activate {
            *on = !*on;
        }
        res
    }

    pub(super) fn checkbox_activated(&self) -> bool {
        self.activate
    }

    pub(super) fn is_last_slot_focused(&self) -> bool {
        self.cur_slots
            .last()
            .is_some_and(|s| self.active_reg_id == Some(s.reg_id))
    }

    pub(super) fn tristate_slot(&mut self, ui: &mut Ui, state: c::CheckState, label: &str) -> bool {
        let res = c::checkbox_tristate(ui, state, label);
        self.click_res(ui, &res, 5.)
    }

    pub(super) fn switch_slot(&mut self, ui: &mut Ui, on: &mut bool, label: &str) -> bool {
        let res = c::switch(ui, on, label);
        let focused = self.register(ui, res.rect, SlotKind::Click, 9.);
        if focused && self.activate {
            *on = !*on;
            return true;
        }
        res.changed()
    }

    pub(super) fn segmented_slot<T: Copy + PartialEq>(
        &mut self,
        ui: &mut Ui,
        current: &mut T,
        options: &[(T, &str)],
        enabled: bool,
    ) -> bool {
        let width = ui.available_width();
        let scope = ui.add_enabled_ui(enabled, |ui| {
            c::segmented_or_menu(ui, "disk-mode", current, options, width)
        });
        let focused = self.register(ui, scope.response.rect, SlotKind::Segmented, 10.);
        scope.inner
            || (enabled
                && focused
                && c::adjust_segment(current, options, self.adjust, self.activate))
    }
}
