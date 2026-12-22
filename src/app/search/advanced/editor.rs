use super::{Command, Scope, SearchState};
use crate::unified::advanced::{
    Document, Draft, Field, Issue, Join, Node, Part, Rule, Target, Validation,
};
use std::collections::{HashSet, VecDeque};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Destination {
    Search,
    Library(u64),
}

pub(super) enum Edit {
    Rule(u64, Rule, bool),
    Join(u64, Join, bool),
    Add(u64, Option<Field>),
    Remove(u64),
    Collapse(u64),
    Source(String),
    Scope(Scope),
    Directories(Option<bool>),
    ClearFilter,
    ClearText,
    ClearExtension,
    Undo,
    Redo,
    Reset,
}

pub(super) struct Editor {
    pub start: SearchState,
    pub dest: Destination,
    pub draft: Draft,
    pub preview: Result<Validation, Issue>,
    pub text: String,
    previous: Option<String>,
    pub next: u64,
    pub collapsed: HashSet<u64>,
    pub snap_layout: bool,
    pub reveal: Option<u64>,
    pub last_width: f32,
    pub natural: f32,
    pub ime: bool,
    pub composing: Option<Edit>,
    pub error: Option<&'static str>,
    pub copied: ui_kit::motion::Feedback,
    pub expression_update: u64,
    pub pending_folder: Option<u64>,
    undo: VecDeque<Draft>,
    redo: Vec<Draft>,
}

impl Editor {
    pub fn new(mut draft: Draft, dest: Destination, mut next: u64) -> Self {
        let text = draft.document.original().to_owned();
        if text.is_empty() {
            draft.add(draft.document.root.id, Some(Field::Name), &mut next);
        }
        let preview = draft.validate();
        Self {
            start: if draft.target == Target::Filter {
                SearchState {
                    advanced: text.clone(),
                    ..draft.state.clone()
                }
            } else {
                draft.state.clone()
            },
            draft,
            dest,
            next,
            preview,
            text,
            previous: None,
            collapsed: HashSet::new(),
            snap_layout: true,
            reveal: None,
            last_width: 0.,
            natural: 0.,
            ime: false,
            composing: None,
            error: None,
            copied: ui_kit::motion::Feedback::default(),
            expression_update: 0,
            pending_folder: None,
            undo: VecDeque::new(),
            redo: vec![],
        }
    }

    pub fn showing_previous(&self) -> bool {
        self.previous.is_some() && !self.draft.document.untouched()
    }

    pub fn reveal_issue(&mut self, id: u64) {
        fn expand(node: &Node, id: u64, collapsed: &mut HashSet<u64>) -> bool {
            if node.id == id
                || node
                    .children()
                    .iter()
                    .any(|child| expand(child, id, collapsed))
            {
                collapsed.remove(&node.id);
                return true;
            }
            false
        }
        expand(&self.draft.document.root, id, &mut self.collapsed);
        self.reveal = Some(id);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub(super) fn follow_save(&mut self, before: &SearchState, after: &SearchState) {
        if self.dest != Destination::Search || self.start != *before || before == after {
            return;
        }
        // A save inside this editor is not an external change. Keep local
        // overrides and undo history, without reattaching an obsolete snapshot.
        self.start.clone_from(after);
        for draft in std::iter::once(&mut self.draft)
            .chain(&mut self.undo)
            .chain(&mut self.redo)
        {
            if draft.state.filter == before.filter {
                draft.state.filter.clone_from(&after.filter);
            }
        }
        if self.text == before.conditions() && before.conditions() != after.conditions() {
            self.change(Edit::Source(after.conditions().to_owned()));
        } else {
            self.preview = self.draft.validate();
        }
    }

    pub fn change(&mut self, edit: Edit) {
        if let Edit::Collapse(id) = edit {
            if !self.collapsed.remove(&id) {
                self.collapsed.insert(id);
            }
            return;
        }
        let source = matches!(&edit, Edit::Source(_));
        let undo = matches!(&edit, Edit::Undo);
        let before = match edit {
            Edit::Undo => {
                let Some(prev) = self.undo.pop_back() else {
                    return;
                };
                std::mem::replace(&mut self.draft, prev)
            }
            Edit::Redo => {
                let Some(next) = self.redo.pop() else {
                    return;
                };
                std::mem::replace(&mut self.draft, next)
            }
            change => {
                let before = self.draft.clone();
                self.modify(change);
                if before == self.draft {
                    return;
                }
                self.redo.clear();
                before
            }
        };
        self.copied = ui_kit::motion::Feedback::default();
        self.error = None;
        let current = &self.draft.document.root;
        if current.id != before.document.root.id {
            self.collapsed.clear();
            self.reveal = None;
            self.snap_layout = true;
        }
        if undo {
            self.redo.push(before);
        } else {
            if self.undo.len() == 64 {
                self.undo.pop_front();
            }
            self.undo.push_back(before);
        }
        // Preserve the last verified expression through incomplete form edits.
        // A user editing raw syntax must always see their exact input instead.
        let next = self.draft.validate();
        if next.is_ok() {
            self.previous = None;
        } else if let Ok(valid) = &mut self.preview {
            self.previous = (!valid.expression.trim().is_empty())
                .then(|| std::mem::take(&mut valid.expression));
        }
        self.preview = next;
        let text = match &self.preview {
            Ok(p) => p.expression.clone(),
            Err(_) if self.draft.document.untouched() => self.draft.document.original().to_owned(),
            Err(_) => self
                .previous
                .as_deref()
                .map_or_else(String::new, str::to_owned),
        };
        if !source && self.text != text {
            self.expression_update = self.expression_update.wrapping_add(1);
        }
        self.text = text;
    }
    fn modify(&mut self, edit: Edit) {
        let d = &mut self.draft;
        match edit {
            Edit::Rule(id, r, negative) => {
                if let Some(node) = d.document.root.find_mut(id) {
                    node.part = Part::Test(r);
                    node.negative = negative;
                }
            }
            Edit::Join(id, mode, negative) => {
                if let Some(node) = d.document.root.find_mut(id)
                    && let Part::Group(join, _) = &mut node.part
                {
                    *join = mode;
                    node.negative = negative;
                }
            }
            Edit::Add(id, field) => {
                let key = d.add(id, field, &mut self.next);
                self.collapsed.remove(&id);
                self.reveal = Some(key);
            }
            Edit::Remove(id) => d.remove(id),
            Edit::Source(text) => d.document = Document::from_input(&text, &mut self.next),
            Edit::Scope(scope) => {
                if matches!((&d.state.scope,&scope),(Scope::Folder(current,_),Scope::Folder(next,_)) if current==next)
                {
                    d.state.scope = scope;
                } else {
                    d.state.set_scope(scope);
                }
            }
            Edit::Directories(value) => {
                if d.state
                    .filter_kind()
                    .is_some_and(|kind| Some(kind) != value)
                {
                    d.state.filter = None;
                }
                d.state.options.directories = value;
            }
            Edit::ClearFilter => d.state.filter = None,
            Edit::ClearText => d.state.text.clear(),
            Edit::ClearExtension => d.state.extension = None,
            Edit::Reset => d.reset(&mut self.next),
            Edit::Collapse(_) | Edit::Undo | Edit::Redo => unreachable!(),
        }
    }

    pub fn shortcut(&mut self, ctx: &egui::Context) -> Option<Command> {
        use egui::{Event, ImeEvent, Key, Modifiers};
        let mut composing = self.ime;
        let mut committed = false;
        ctx.input(|i| {
            for e in &i.events {
                match e {
                    Event::Ime(ImeEvent::Preedit(v)) => {
                        self.ime = !v.is_empty();
                        composing = true;
                    }
                    Event::Ime(ImeEvent::Commit(value)) => {
                        self.ime = false;
                        composing = true;
                        committed = !value.is_empty();
                    }
                    Event::Ime(ImeEvent::Disabled) => {
                        self.ime = false;
                        composing = true;
                    }
                    Event::WindowFocused(false) => self.ime = false,
                    _ => {}
                }
            }
        });
        if ctx.input(|i| i.pointer.any_pressed()) {
            ui_kit::components::set_keyboard_focus_visible(ctx, false);
        }
        if composing {
            if !self.ime && !committed {
                self.composing = None;
            }
            // Return commits the input method candidate. In a multiline
            // expression it must not insert a second, literal newline.
            ctx.input_mut(|i| {
                i.consume_key(Modifiers::NONE, Key::Enter);
                i.consume_key(Modifiers::NONE, Key::Escape);
            });
            return None;
        }
        if egui::Popup::is_any_open(ctx) {
            // The open menu handles arrows, never the controls behind it.
            ctx.memory_mut(|m| {
                m.move_focus(egui::FocusDirection::None);
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            return None;
        }
        if ctx.input(|i| {
            i.key_pressed(Key::Tab) || i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::ArrowUp)
        }) {
            ui_kit::components::set_keyboard_focus_visible(ctx, true);
        }
        let focused = ctx.memory(egui::Memory::focused);
        let text = focused.is_some_and(|id| ui_kit::components::is_text_input_id(ctx, id));
        let take = |mods, k| ctx.input_mut(|i| i.consume_key(mods, k));
        if take(Modifiers::COMMAND, Key::W) || take(Modifiers::NONE, Key::Escape) {
            return Some(Command::Close);
        }
        if take(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) {
            self.change(Edit::Redo);
        } else if take(Modifiers::COMMAND, Key::Z) {
            self.change(Edit::Undo);
        } else if take(Modifiers::COMMAND, Key::Enter)
            || ((text || focused.is_none()) && take(Modifiers::NONE, Key::Enter))
        {
            return Some(Command::Apply);
        }
        None
    }
    pub fn is_filter(&self) -> bool {
        self.draft.target == Target::Filter
    }
}
