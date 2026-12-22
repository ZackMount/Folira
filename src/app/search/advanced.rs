mod editor;
pub(crate) mod labels;
mod layout;
pub(super) mod pages;
use pages::{Action, Saving};
mod rows;
mod view;

use super::{
    App, Context, DialogResult, Location, Scope, SearchState, Strings, Window as LibraryWindow,
};
use crate::unified::{
    Depth, Root,
    advanced::{Draft, Problem},
};
use editor::{Destination, Edit, Editor};
use ui_kit::{
    components::Icon,
    macos,
    viewport::{self, AuxiliarySpec},
};

use super::ADVANCED_ID as WINDOW;

pub(super) enum Request {
    Search(SearchState, Option<u64>),
    Filter(u64, String),
    Bookmark(u64, SearchState),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Close,
    Apply,
    ChooseFolder,
    Bookmark,
    SaveFilter,
    Copy,
    Reload,
}

#[derive(Default)]
struct Locations {
    volumes: Vec<(Root, String)>,
    folders: Vec<Location>,
    error: Option<&'static str>,
    library_busy: bool,
}

fn problem(p: Problem, s: &Strings) -> &'static str {
    match p {
        Problem::Missing => s.adv_missing,
        Problem::Invalid => s.adv_invalid,
        Problem::Nesting => s.adv_depth_error,
        Problem::Range => s.adv_range,
    }
}

#[derive(Default)]
pub(in crate::app) struct Window {
    pub open: bool,
    session: u64,
    editor: Option<Editor>,
    saving: Option<Box<Saving>>,
}

impl Window {
    pub fn title(s: &Strings) -> String {
        format!("{} — {}", s.advanced_search, crate::NAME)
    }
    fn start(&mut self, request: Request) {
        self.session = self.session.wrapping_add(1);
        let mut next = 1;
        let (draft, dest, reveal) = match request {
            Request::Search(state, id) => {
                (Draft::search(&state, &mut next), Destination::Search, id)
            }
            Request::Filter(id, text) => (
                Draft::filter(&text, &mut next),
                Destination::Library(id),
                None,
            ),
            Request::Bookmark(id, state) => (
                Draft::search(&state, &mut next),
                Destination::Library(id),
                None,
            ),
        };
        let mut editor = Editor::new(draft, dest, next);
        editor.reveal = reveal;
        self.editor = Some(editor);
        self.open = true;
    }
}

impl App {
    pub(super) fn open_advanced(&mut self, ctx: &Context, request: Request) {
        let s = self.state.locale.strings();
        if !self.advanced.open {
            crate::panels::search::autocomplete_dismiss(ctx);
            self.advanced.finish_close(ctx);
            self.advanced.start(request);
        }
        macos::focus_named(&Window::title(s));
        ctx.request_repaint();
    }

    fn advanced_locations(&self, ctx: &Context, scope: &Scope, s: &Strings) -> Locations {
        let mut locations = Locations {
            library_busy: self.search.busy(),
            ..Default::default()
        };
        let Some(c) = super::super::frame_read(ctx, &self.files.engine.catalog) else {
            locations.error = Some(s.updating);
            return locations;
        };
        let model = &self.files.model;
        for (&id, loaded) in &c.volumes {
            if model.filter.enabled.contains(&id) {
                let index = loaded.index();
                locations
                    .volumes
                    .push((Root::capture(index), index.volume.name.clone()));
            }
        }
        let selected = model
            .selected
            .primary_current(&c)
            .filter(|key| c.volumes[&key.volume].index().is_dir(key.entry))
            .map(|key| Location::at(c.volumes[&key.volume].index(), key.entry));
        let active = if let Scope::Folder(folder, _) = scope {
            Some(folder.clone())
        } else {
            None
        };
        for folder in [active, selected, super::disk_location(model, &c)]
            .into_iter()
            .flatten()
        {
            if !locations.folders.contains(&folder) {
                locations.folders.push(folder);
            }
        }
        if *scope != Scope::Global {
            let mut filter = crate::engine::Filter {
                enabled: model.filter.enabled.clone(),
                state: SearchState {
                    scope: scope.clone(),
                    ..Default::default()
                },
            };
            locations.error = filter
                .resolve(&c)
                .unavailable
                .map(|why| super::unavailable(why, s));
        }
        locations
    }

    pub(in crate::app) fn show_advanced(&mut self, ctx: &Context) {
        if macos::is_hidden()
            || (!self.advanced.open && !viewport::is_auxiliary_closing(ctx, WINDOW))
        {
            return;
        }
        let s = self.state.locale.strings();
        let mut locations = Locations::default();
        let mut stale = false;
        if self.advanced.open
            && let Some(editor) = &self.advanced.editor
        {
            stale = match editor.dest {
                Destination::Search => editor.start != self.files.model.filter.state,
                Destination::Library(id) => !self
                    .advanced
                    .library_owner(&self.search)
                    .draft_matches(id, &editor.start),
            };
            if !editor.is_filter() {
                locations = self.advanced_locations(ctx, &editor.draft.state.scope, s);
            }
        }
        let win = &mut self.advanced;
        let title = Window::title(s);
        let mut open = win.open;
        let mut action = None;
        let height = win.height(ctx);
        viewport::fading_auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: WINDOW,
                title: s.advanced_search,
                window_title: &title,
                icon: Icon::Sliders,
                default_size: [704., layout::MIN_HEIGHT],
                min_size: [494., layout::MIN_HEIGHT],
                target_height: Some(height),
                resizable: true,
                floating: false,
                capture_keys: true,
            },
            &mut open,
            |ui, keep| {
                if let Some(event) = win.page(
                    ui,
                    s,
                    &locations,
                    stale,
                    self.files.searches.data(),
                    &self.files.model,
                ) {
                    if matches!(event, Action::Execute(Command::Close)) {
                        *keep = false;
                    } else {
                        action = Some(event);
                    }
                }
            },
        );
        win.open = open;
        if !open {
            if !viewport::is_auxiliary_closing(ctx, WINDOW) {
                if win.returning_to_library() && self.search.open {
                    macos::focus_named(&LibraryWindow::title(s));
                }
                win.finish_close(ctx);
                macos::sync_after_auxiliary_close();
                ctx.request_repaint();
            }
            return;
        }
        if (height - win.height(ctx)).abs() > 0.5 {
            ctx.request_repaint();
        }
        if let Some(event) = action {
            match event {
                Action::Execute(cmd) => self.advanced_command(ctx, cmd),
                Action::Visual(request) => win.start(request),
                Action::Back if win.editor.is_some() => win.editor = None,
                Action::Back => win.resume(),
                Action::Save(edit) => {
                    let before = self.files.model.filter.state.clone();
                    match self.persist_library_edit(ctx, edit) {
                        Ok(()) => {
                            self.advanced.resume();
                            self.advanced
                                .editor
                                .as_mut()
                                .expect("resumed draft")
                                .follow_save(&before, &self.files.model.filter.state);
                        }
                        Err(msg) => {
                            self.advanced.saving.as_mut().expect("save form").form.error =
                                Some(msg);
                        }
                    }
                }
            }
            ctx.request_repaint();
        }
    }

    fn advanced_command(&mut self, ctx: &Context, command: Command) {
        let s = self.state.locale.strings();
        let win = &mut self.advanced;
        let nested = win.saving.is_some();
        let owner = win
            .saving
            .as_mut()
            .map_or(&mut self.search, |save| &mut save.form);
        let editor = win.editor.as_mut().expect("open editor");
        match command {
            Command::Reload => {
                if editor.dest == Destination::Search {
                    win.start(Request::Search(self.files.model.filter.state.clone(), None));
                } else if let Destination::Library(id) = editor.dest
                    && owner.owns_editor(id)
                    && let Some(request) = owner.visual_request()
                {
                    win.start(request);
                } else {
                    win.open = false;
                }
            }
            Command::ChooseFolder => {
                let sender = self.dialogs.tx.clone();
                let repaint = ctx.clone();
                let ticket = win.session;
                if editor.pending_folder.is_none() {
                    editor.pending_folder = Some(ticket);
                    if !macos::panel::pick_directory(s.scope_label, move |chosen| {
                        if sender
                            .send(DialogResult::AdvancedFolder(ticket, chosen))
                            .is_ok()
                        {
                            repaint.request_repaint();
                        }
                    }) {
                        editor.pending_folder = None;
                        editor.error = Some(s.scope_lost);
                    }
                }
            }
            Command::Copy => {
                if let Ok(valid) = &editor.preview
                    && !valid.expression.trim().is_empty()
                {
                    ctx.copy_text(valid.expression.clone());
                    editor.copied = ui_kit::motion::Feedback::start(ctx);
                }
            }
            Command::Apply | Command::Bookmark | Command::SaveFilter => {
                let Ok(valid) = &editor.preview else { return };
                match command {
                    Command::Apply => match editor.dest {
                        Destination::Search => {
                            if editor.start != self.files.model.filter.state {
                                return;
                            }
                            let state = editor.draft.applied(valid);
                            win.open = false;
                            self.apply_search(ctx, state);
                            self.commit_search_history(ctx);
                        }
                        Destination::Library(id) => {
                            if owner.finish_visual(id, &editor.start, valid) {
                                if nested {
                                    win.editor = None;
                                } else {
                                    win.open = false;
                                }
                            }
                        }
                    },
                    Command::SaveFilter | Command::Bookmark => {
                        if owner.busy() {
                            editor.error = Some(s.adv_busy);
                            macos::focus_named(&LibraryWindow::title(s));
                            return;
                        }
                        let library = self.files.searches.data();
                        let mut form = LibraryWindow::default();
                        if command == Command::SaveFilter {
                            form.propose_filter(&valid.expression, library, s);
                        } else {
                            form.propose_bookmark(&editor.draft.applied(valid), library, s);
                        }
                        win.suspend(form);
                    }
                    _ => unreachable!(),
                }
            }
            Command::Close => unreachable!(),
        }
    }

    pub(in crate::app) fn advanced_folder(
        &mut self,
        ctx: &Context,
        ticket: u64,
        path: Option<&std::path::Path>,
    ) {
        if !self.advanced.open || self.advanced.session != ticket {
            return;
        }
        let Some(editor) = &mut self.advanced.editor else {
            return;
        };
        if editor.pending_folder.take() != Some(ticket) {
            return;
        }
        let Some(path) = path else { return };
        let location = self.resolve_search_folder(ctx, path);
        let s = self.state.locale.strings();
        let editor = self
            .advanced
            .editor
            .as_mut()
            .expect("active folder request");
        match location {
            Ok(folder) => editor.change(Edit::Scope(Scope::Folder(folder, Depth::Recursive))),
            Err(error) => editor.error = Some(error),
        }
        macos::focus_named(&Window::title(s));
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests;
