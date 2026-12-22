use super::{Confirm, Draft, ExportKind, FilterId, Library, Page, Window, c};
use crate::app::search::export::FileFormat;
use egui::{Context, Event, Key, Modifiers, Response, Ui};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::app::search) enum Focus {
    Sidebar,
    #[default]
    Content,
    Add,
    Reset,
    Record,
    Clear,
    Edit,
    MoveUp,
    MoveDown,
    Delete,
    Name,
    Expression,
    RestoreExpression,
    Visual,
    Save,
    Cancel,
    Replace,
    Source,
    Recursive,
    Format,
    Field(usize),
    Export,
}

#[derive(Default)]
pub(super) struct Keys {
    activate: bool,
    scroll: bool,
    composing: bool,
    request_field: Option<Focus>,
}

impl Window {
    pub(super) fn rows_count(&self, lib: &Library) -> usize {
        match self.page {
            Page::Filters => lib.filters().len(),
            Page::History => lib.history().len(),
            Page::Bookmarks => lib.bookmarks().len(),
            Page::Export => 0,
        }
    }
    pub(super) fn primary(&self, lib: &Library) -> Focus {
        if self.rows_count(lib) > 0 {
            return Focus::Content;
        }
        match self.page {
            Page::Export => Focus::Source,
            Page::History => Focus::Record,
            _ => Focus::Add,
        }
    }
    fn controls(&self, lib: &Library) -> Vec<Focus> {
        use Focus as F;
        if let Some(draft) = &self.draft {
            let mut fields = vec![F::Name];
            if matches!(draft, Draft::Filter(_)) {
                fields.push(F::Expression);
                if self.original(lib).is_some_and(|v| v != self.expr) {
                    fields.push(F::RestoreExpression);
                }
            }
            fields.extend([F::Visual, F::Save, F::Cancel]);
            if matches!(draft, Draft::Bookmark { id: Some(_), .. }) {
                fields.push(F::Replace);
            }
            return fields;
        }
        let mut slots = vec![F::Sidebar];
        let count = self.rows_count(lib);
        match self.page {
            Page::Filters => slots.extend([F::Add, F::Reset]),
            Page::Bookmarks => slots.push(F::Add),
            Page::History => {
                slots.push(F::Record);
                if count > 0 {
                    slots.push(F::Clear);
                }
            }
            Page::Export => {
                slots.push(F::Source);
                if self.kind == ExportKind::Folder {
                    slots.push(F::Recursive);
                }
                if matches!(self.kind, ExportKind::Results | ExportKind::Selection) {
                    slots.push(F::Format);
                }
                if self.kind != ExportKind::Extensions && self.format == FileFormat::Csv {
                    slots.extend((0..self.fields.len()).map(F::Field));
                }
                slots.push(F::Export);
            }
        }
        if count > 0 {
            slots.push(F::Content);
            let editable =
                self.page != Page::Filters || lib.filters()[self.cursor].id != FilterId::All;
            if self.page != Page::History {
                if editable {
                    slots.push(F::Edit);
                }
                if self.cursor > 0 {
                    slots.push(F::MoveUp);
                }
                if self.cursor + 1 < count {
                    slots.push(F::MoveDown);
                }
            }
            if editable {
                slots.push(F::Delete);
            }
        }
        slots
    }
    pub(super) fn move_focus(&mut self, ctx: &Context, next: Focus) {
        self.focus = next;
        self.keys.scroll = true;
        self.keys.request_field = matches!(next, Focus::Name | Focus::Expression).then_some(next);
        ctx.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        c::set_keyboard_focus_visible(ctx, true);
        ctx.request_repaint();
    }
    fn escape(&mut self, ctx: &Context, lib: &Library, open: &mut bool) {
        if self.origin == super::EditOrigin::Advanced {
            *open = false;
            return;
        }
        if self.draft.take().is_none() && self.confirm.take().is_none() {
            *open = false;
        }
        self.error = None;
        self.move_focus(ctx, self.primary(lib));
    }

    pub(super) fn handle_keys(&mut self, ui: &Ui, lib: &Library, open: &mut bool) {
        let ctx = ui.ctx();
        self.keys.activate = false;
        let interrupted = self.reconcile(lib);
        self.keys.scroll = std::mem::take(&mut self.reveal_cursor);
        let total = self.rows_count(lib);
        self.cursor = self.cursor.min(total.saturating_sub(1));
        if self.focus == Focus::Content && total == 0 {
            self.focus = self.primary(lib);
        }
        if interrupted {
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Space));
            return;
        }
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        if take(ctx, Modifiers::COMMAND, Key::W) {
            *open = false;
            return;
        }
        if self.draft.is_some() && self.keys.ime(ctx) {
            return;
        }
        // egui has already scheduled automatic traversal at begin_pass. A single owner
        // must decide where each key goes, including in native auxiliary viewports.
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
        if let Some(id) = ctx.memory(egui::Memory::focused)
            && (self.draft.is_none() || !c::is_text_input_id(ctx, id))
        {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        if take(ctx, Modifiers::NONE, Key::Escape) {
            self.escape(ctx, lib, open);
            return;
        }
        if let Some(confirm) = &self.confirm {
            self.focus = match confirm {
                Confirm::Delete(_) => Focus::Delete,
                Confirm::Toolbar if self.page == Page::History => Focus::Clear,
                Confirm::Toolbar => Focus::Reset,
            };
            self.keys.activate = confirm_key(ctx);
            if self.keys.activate {
                ctx.request_repaint();
            }
            return;
        }
        if self.draft.is_none()
            && let Some(page) = ctx.input_mut(|i| crate::commands::take_page(i, &Page::ALL))
        {
            if page != self.page {
                self.switch(page);
            }
            self.move_focus(ctx, Focus::Sidebar);
            return;
        }
        if let Some(reverse) = crate::app::navigation::consume_tab(ctx) {
            self.cycle(ctx, lib, reverse);
            return;
        }
        if self.draft.is_some() {
            self.keys.activate = editor_activation(ctx, self.focus);
            return;
        }
        suppress_held_actions(ctx);
        if self.focus == Focus::Sidebar {
            match c::sidebar_keys(ctx, &Page::ALL, self.page) {
                Some(c::SidebarAction::Select(page)) => self.switch(page),
                Some(c::SidebarAction::Content { .. }) => self.move_focus(ctx, self.primary(lib)),
                Some(c::SidebarAction::Close) => *open = false,
                None => (),
            }
            return;
        }
        if let Some(key) = direction(ctx) {
            self.navigate(ui, lib, key, total);
        } else if take(ctx, Modifiers::NONE, Key::Enter) || take(ctx, Modifiers::NONE, Key::Space) {
            self.keys.activate = true;
        } else if total > 0
            && self.row_focused()
            && (take(ctx, Modifiers::NONE, Key::Delete)
                || take(ctx, Modifiers::NONE, Key::Backspace))
        {
            if self.controls(lib).contains(&Focus::Delete) {
                self.move_focus(ctx, Focus::Delete);
                self.confirm = Some(Confirm::Delete(super::RowKey::at(
                    lib,
                    self.page,
                    self.cursor,
                )));
            }
        } else if total > 0
            && take(ctx, Modifiers::NONE, Key::F2)
            && self.controls(lib).contains(&Focus::Edit)
        {
            self.move_focus(ctx, Focus::Edit);
            self.keys.activate = true;
        }
    }
    fn row_focused(&self) -> bool {
        matches!(
            self.focus,
            Focus::Content | Focus::Edit | Focus::MoveUp | Focus::MoveDown | Focus::Delete
        )
    }
    pub(super) fn take_row_key(&mut self) -> Option<Focus> {
        if self.keys.activate && self.row_focused() && self.focus != Focus::Content {
            self.keys.activate = false;
            return Some(self.focus);
        }
        None
    }
    fn cycle(&mut self, ctx: &Context, lib: &Library, reverse: bool) {
        let slots = self.controls(lib);
        let at = slots.iter().position(|f| *f == self.focus).unwrap_or(0);
        let i = if reverse {
            at + slots.len() - 1
        } else {
            at + 1
        };
        self.move_focus(ctx, slots[i % slots.len()]);
    }
    fn navigate(&mut self, ui: &Ui, lib: &Library, key: Key, total: usize) {
        let ctx = ui.ctx();
        let back = matches!(key, Key::ArrowUp | Key::ArrowLeft | Key::PageUp | Key::Home);
        let horizontal = matches!(key, Key::ArrowLeft | Key::ArrowRight);
        if self.page == Page::Export {
            if key == Key::ArrowLeft
                && self.focus == Focus::Source
                && self.kind == ExportKind::Results
            {
                self.move_focus(ctx, Focus::Sidebar);
            } else if horizontal && matches!(self.focus, Focus::Source | Focus::Format) {
                self.step_export(back);
                c::set_keyboard_focus_visible(ctx, true);
                ctx.request_repaint();
            } else {
                self.cycle(ctx, lib, back);
            }
            return;
        }
        if horizontal {
            if key == Key::ArrowLeft
                && matches!(self.focus, Focus::Content | Focus::Add | Focus::Record)
            {
                self.move_focus(ctx, Focus::Sidebar);
            } else {
                self.cycle(ctx, lib, back);
            }
        } else if total == 0 {
            self.move_focus(ctx, Focus::Sidebar);
            let step = if back { Page::ALL.len() - 1 } else { 1 };
            self.switch(Page::ALL[(self.page as usize + step) % Page::ALL.len()]);
        } else if self.focus != Focus::Content {
            self.move_focus(ctx, Focus::Content);
        } else {
            let page = ((ui.available_height() - 96.) / super::list::row_height(ui.ctx()))
                .floor()
                .max(1.) as usize;
            let step = match key {
                Key::Home | Key::End => total,
                Key::PageUp | Key::PageDown => page,
                _ => 1,
            };
            self.cursor = if back {
                self.cursor.saturating_sub(step)
            } else {
                (self.cursor + step).min(total - 1)
            };
            self.move_focus(ctx, Focus::Content);
        }
    }
    pub(in crate::app::search) fn chosen(&self, slot: Focus) -> bool {
        self.focus == slot && self.keys.activate
    }
    pub(in crate::app::search) fn control(&mut self, ui: &Ui, slot: Focus, r: &Response) -> bool {
        let hit = r.clicked();
        if hit {
            self.focus = slot;
        }
        let focused = self.focus == slot;
        c::paint_focus_ring_if(ui, r.rect, ui_kit::theme::Radius::CONTROL, focused);
        if focused && self.keys.scroll {
            r.scroll_to_me(None);
        }
        let activated = self.chosen(slot) && r.enabled();
        if activated {
            self.keys.activate = false;
        }
        hit || activated
    }
    pub(super) fn target_row(&self) -> Option<usize> {
        self.keys.scroll.then_some(self.cursor)
    }
    pub(super) fn field(&mut self, r: &Response, which: Focus) {
        if self.keys.request_field == Some(which) {
            r.request_focus();
            self.keys.request_field = None;
        }
        if r.clicked() {
            self.focus = which;
        }
    }
    pub(super) fn start_editor(&mut self) {
        self.keys = Keys {
            request_field: Some(Focus::Name),
            ..Keys::default()
        };
        self.focus = Focus::Name;
    }
    pub(super) fn reset_keys(&mut self) {
        self.keys = Keys::default();
    }
}
impl Keys {
    fn ime(&mut self, ctx: &Context) -> bool {
        let mut used = false;
        ctx.input(|i| {
            for ev in &i.events {
                if let Event::Ime(e) = ev {
                    match e {
                        egui::ImeEvent::Preedit(value) => {
                            self.composing = !value.is_empty();
                            used = true;
                        }
                        egui::ImeEvent::Commit(_) => {
                            self.composing = false;
                            used = true;
                        }
                        egui::ImeEvent::Disabled => self.composing = false,
                        egui::ImeEvent::Enabled => (),
                    }
                }
            }
        });
        self.composing || used
    }
}
fn direction(ctx: &Context) -> Option<Key> {
    [
        Key::ArrowUp,
        Key::ArrowDown,
        Key::ArrowLeft,
        Key::ArrowRight,
        Key::Home,
        Key::End,
        Key::PageUp,
        Key::PageDown,
    ]
    .into_iter()
    .find(|&k| take(ctx, Modifiers::NONE, k))
}
fn take(ctx: &Context, modifiers: Modifiers, key: Key) -> bool {
    ctx.input_mut(|i| i.consume_key(modifiers, key))
}

fn editor_activation(ctx: &Context, focus: Focus) -> bool {
    // Space belongs to the text field while editing.
    let keys: &[_] = if matches!(focus, Focus::Name | Focus::Expression) {
        &[Key::Enter]
    } else {
        &[Key::Enter, Key::Space]
    };
    ctx.input_mut(|i| c::take_activation(i, keys))
}

fn confirm_key(ctx: &Context) -> bool {
    ctx.input_mut(|i| c::take_activation(i, &[Key::Enter]))
}

fn suppress_held_actions(ctx: &Context) {
    ctx.input_mut(|i| {
        i.events.retain(|event| {
            !matches!(
                event,
                Event::Key {
                    key: Key::Enter | Key::Space | Key::Delete | Key::Backspace | Key::F2,
                    repeat: true,
                    pressed: true,
                    ..
                }
            )
        });
    });
}
