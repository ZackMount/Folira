use super::{App, Context, ExportKind, Tool, description, filter_name};
use crate::{
    browser::Model,
    i18n::Strings,
    unified::{
        Definition, Edit, EditError, FilterId, FilterStatus, Library, Location, SearchState,
    },
};
use egui::Ui;
mod editor;
mod expression;
mod keyboard;
pub(super) use keyboard::Focus;
mod list;
mod transitions;
use transitions::RowKey;
use ui_kit::{
    components::{self as c, Icon},
    theme::{self, Space, palette},
    viewport::{self, AuxiliarySpec, fading_auxiliary_window},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Filters,
    History,
    #[default]
    Bookmarks,
    Export,
}

impl Page {
    const ALL: [Self; 4] = [Self::Filters, Self::History, Self::Bookmarks, Self::Export];
    fn item(self, s: &Strings) -> (Self, Icon, &str) {
        match self {
            Self::Filters => (self, Icon::Filter, s.presets),
            Self::History => (self, Icon::History, s.recent_searches),
            Self::Bookmarks => (self, Icon::Bookmark, s.bookmarks),
            Self::Export => (self, Icon::Export, s.export_list.trim_end_matches('…')),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditOrigin {
    Library,
    Shortcut,
    Advanced,
}
enum Draft {
    Filter(Option<FilterId>),
    Bookmark {
        id: Option<u64>,
        state: Box<SearchState>,
    },
}
enum Change {
    Edit(Edit),
    Apply(SearchState),
    Export,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Confirm {
    Toolbar,
    Delete(RowKey),
}

pub(crate) struct Window {
    pub open: bool,
    pub page: Page,
    pub kind: ExportKind,
    pub(super) format: super::export::FileFormat,
    pub fields: [bool; 8],
    pub recursive: bool,
    draft: Option<Draft>,
    draft_id: u64,
    painted_draft: Option<u64>,
    visual: Option<super::advanced::Request>,
    origin: EditOrigin,
    name: String,
    expr: String,
    pub(super) focus: Focus,
    keys: keyboard::Keys,
    cursor: usize,
    selected: Option<(RowKey, u64)>,
    reveal_cursor: bool,
    rows_motion: c::ReorderRows<RowKey>,
    content_height: f32,
    confirm: Option<Confirm>,
    pub(super) folder: Option<Location>,
    pub(super) error: Option<&'static str>,
}
impl Default for Window {
    fn default() -> Self {
        Self {
            open: false,
            page: Page::Bookmarks,
            kind: ExportKind::Results,
            format: super::export::FileFormat::Csv,
            fields: [true; 8],
            recursive: true,
            draft: None,
            draft_id: 0,
            painted_draft: None,
            visual: None,
            origin: EditOrigin::Library,
            name: String::new(),
            expr: String::new(),
            focus: Focus::Content,
            keys: keyboard::Keys::default(),
            cursor: 0,
            selected: None,
            reveal_cursor: false,
            rows_motion: c::ReorderRows::default(),
            content_height: 0.,
            confirm: None,
            folder: None,
            error: None,
        }
    }
}
impl Window {
    pub fn title(s: &Strings) -> String {
        format!("{} — {}", s.search_library, crate::NAME)
    }
    pub fn show_page(&mut self, tool: Tool, model: &Model, lib: &Library, s: &Strings) {
        self.open = true;
        self.focus = Focus::Content;
        self.switch(match tool {
            Tool::Filters => Page::Filters,
            Tool::Bookmarks | Tool::Save => Page::Bookmarks,
            Tool::History => Page::History,
            Tool::Export => Page::Export,
            _ => unreachable!(),
        });
        if tool == Tool::Filters
            && let Some(active) = model
                .filter
                .state
                .filter
                .as_ref()
                .or_else(|| lib.selected(&model.filter.state))
            && let Some(row) = RowKey::Filter(active.id).find(lib)
        {
            self.cursor = row;
        }
        if tool == Tool::Save {
            self.bookmark(&model.filter.state, lib, s);
            self.origin = EditOrigin::Shortcut;
        }
    }
    fn switch(&mut self, page: Page) {
        self.reset_keys();
        self.content_height = 0.;
        self.page = page;
        self.origin = EditOrigin::Library;
        self.cursor = 0;
        self.selected = None;
        self.reveal_cursor = true;
        self.rows_motion = c::ReorderRows::default();
        self.draft = None;
        self.confirm = None;
        self.error = None;
    }
    fn bookmark(&mut self, state: &SearchState, lib: &Library, s: &Strings) {
        if let Some(i) = lib.saved_search(state) {
            let saved = &lib.bookmarks()[i];
            self.cursor = i;
            self.start(
                Draft::Bookmark {
                    id: Some(saved.id),
                    state: Box::new(saved.state.clone()),
                },
                saved.name.clone(),
                String::new(),
            );
            return;
        }
        let mut name = state.text.trim().to_owned();
        if name.is_empty() || lib.bookmark_name_taken(&name, None) {
            name = description(state, s);
        }
        if lib.bookmark_name_taken(&name, None) {
            let base = name;
            let mut n = 2;
            loop {
                name = format!("{base} ({n})");
                if !lib.bookmark_name_taken(&name, None) {
                    break;
                }
                n += 1;
            }
        }
        self.start(
            Draft::Bookmark {
                id: None,
                state: Box::new(state.clone()),
            },
            name,
            String::new(),
        );
    }
    fn start(&mut self, draft: Draft, name: String, expr: String) {
        self.origin = EditOrigin::Library;
        self.start_editor();
        self.reveal_cursor = true;
        self.draft_id = self.draft_id.wrapping_add(1);
        self.draft = Some(draft);
        self.name = name;
        self.expr = expr;
        self.error = None;
        self.confirm = None;
    }
    fn body(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        model: &Model,
        s: &Strings,
        open: &mut bool,
    ) -> Option<Change> {
        if ui.input(|i| i.pointer.any_pressed()) {
            if self.draft.is_none() {
                self.focus = Focus::Content;
            }
            c::set_keyboard_focus_visible(ui.ctx(), false);
        }
        self.handle_keys(ui, library, open);
        self.selected = self.selection(library);

        let items = Page::ALL.map(|page| page.item(s));
        let size = ui.available_size();
        let gap = theme::look(ui.ctx()).gap;
        let width = c::sidebar_width(ui.ctx(), items.iter().map(|i| i.2), size.x);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            let mut sidebar = c::sidebar_ui(ui, "library-sidebar", egui::vec2(width, size.y));
            if self.draft.is_none()
                && ui.input(|i| {
                    i.pointer.any_pressed()
                        && i.pointer
                            .interact_pos()
                            .is_some_and(|p| sidebar.max_rect().contains(p))
                })
            {
                self.focus = Focus::Sidebar;
            }
            let mut page = self.page;
            if c::navigation_list_focused(
                &mut sidebar,
                "library-nav",
                &mut page,
                &items,
                self.focus == Focus::Sidebar,
            ) {
                self.switch(page);
                self.focus = Focus::Sidebar;
            }
            let (_, icon, title) = page.item(s);
            let (icon, title) = self.editor_heading(s).unwrap_or((icon, title));
            let body_size = egui::vec2((size.x - width - gap).max(1.), size.y);
            c::page_card(
                ui,
                ui.id().with("library-pages"),
                body_size,
                Some(page as usize),
                icon,
                title,
                |ui| {
                    let stage = ui.available_rect_before_wrap();
                    c::animated_page_switch(
                        ui,
                        ui.id().with("editor"),
                        usize::from(self.draft.is_some()),
                        c::PageAxis::Horizontal,
                        stage,
                        |ui| self.page_body(ui, library, model, s),
                    )
                },
            )
        })
        .inner
    }
    fn list_height(ctx: &Context, toolbar: f32, total: usize) -> f32 {
        toolbar + total as f32 * list::row_height(ctx) + 2. * theme::FOCUS_RING_BLEED
    }

    fn target_height(&self, ctx: &Context, library: &Library) -> Option<f32> {
        // On opening, AppKit needs the destination before the first frame.
        // Wrapped controls and editors report their exact height during layout.
        let height =
            if self.content_height == 0. && self.draft.is_none() && self.page != Page::Export {
                let button = c::ButtonSpec {
                    size: c::Size::Sm,
                    variant: c::Variant::Primary,
                    ..Default::default()
                };
                Self::list_height(
                    ctx,
                    button.height(ctx) + Space::SM,
                    self.rows_count(library),
                )
            } else {
                self.content_height
            };
        c::page_window_height(theme::look(ctx), height)
    }

    fn page_body(
        &mut self,
        ui: &mut Ui,
        library: &Library,
        model: &Model,
        s: &Strings,
    ) -> Option<Change> {
        if self.draft.is_none() && self.page != Page::Export {
            return c::surface(ui, c::SurfaceKind::Canvas, Space::MD, |ui| {
                ui.spacing_mut().item_spacing.y = Space::SM;
                let top = ui.cursor().top();
                self.error_label(ui);
                let empty_history = self.page == Page::History && library.history().is_empty();
                let (total, change) =
                    c::animated_inline(ui, "library-toolbar", empty_history, |ui| {
                        self.actions(ui, library, model, s)
                    });
                self.content_height = Self::list_height(ui.ctx(), ui.cursor().top() - top, total);
                let stage = ui.available_rect_before_wrap();
                c::animated_list(ui, ui.id().with("list-state"), stage, |ui| {
                    (
                        u64::from(total == 0),
                        self.rows(ui, library, model, s, total),
                    )
                })
                .or(change)
            })
            .inner;
        }
        if self.draft.is_some() {
            return self.editor(ui, library, model, s).map(Change::Edit);
        }
        c::page_scroll(ui, |ui| {
            ui.spacing_mut().item_spacing.y = Space::MD;
            let top = ui.cursor().top();
            self.error_label(ui);
            let change = self.export_options(ui, model, s).then_some(Change::Export);
            self.content_height = (ui.min_rect().max.y - top).max(0.);
            change
        })
    }
    fn error_label(&self, ui: &mut Ui) {
        if let Some(msg) = self.error {
            c::wrap_caption(ui, msg, palette(ui.ctx()).red);
        }
    }
}
impl App {
    pub(in crate::app) fn show_search_window(&mut self, ctx: &Context) {
        let hosted = viewport::is_auxiliary_closing(ctx, super::LIBRARY_ID);
        if ui_kit::macos::is_hidden() || (!self.search.open && !hosted) {
            return;
        }
        let s = self.state.locale.strings();
        let title = Window::title(s);
        if self.search.page == Page::Export {
            self.search.folder = crate::app::frame_read(ctx, &self.files.engine.catalog)
                .and_then(|c| super::disk_location(&self.files.model, &c));
        }
        let target_height = self.search.target_height(ctx, self.files.searches.data());
        let mut open = self.search.open;
        let mut action = None;
        fading_auxiliary_window(
            ctx,
            AuxiliarySpec {
                id_salt: super::LIBRARY_ID,
                title: s.search_library,
                window_title: &title,
                icon: Icon::Bookmark,
                default_size: [760., 540.],
                min_size: [620., 440.],
                target_height,
                resizable: true,
                floating: false,
                capture_keys: true,
            },
            &mut open,
            |ui, keep| {
                action =
                    self.search
                        .body(ui, self.files.searches.data(), &self.files.model, s, keep);
            },
        );
        if open && self.search.target_height(ctx, self.files.searches.data()) != target_height {
            ctx.request_repaint();
        }
        self.search.open = open;
        if let Some(request) = self.search.visual.take()
            && open
        {
            self.open_advanced(ctx, request);
        }
        match action {
            Some(Change::Apply(state)) => {
                self.search.open = false;
                self.apply_search(ctx, state);
            }
            Some(Change::Edit(edit)) => {
                let close = self.search.origin == EditOrigin::Shortcut;
                let created = matches!(
                    edit,
                    Edit::CreateFilter { .. } | Edit::CreateBookmark { .. }
                );
                let moving = matches!(edit, Edit::MoveFilter(..) | Edit::MoveBookmark(..));
                if self.edit_search(ctx, edit) {
                    self.search.committed(self.files.searches.data(), created);
                    if close {
                        self.search.open = false;
                    }
                } else if moving {
                    self.search.restore_selection(self.files.searches.data());
                }
            }
            Some(Change::Export) => self.export_dialog(ctx),
            None => {}
        }
        if !self.search.open {
            if !viewport::is_auxiliary_closing(ctx, super::LIBRARY_ID) {
                ui_kit::macos::sync_after_auxiliary_close();
            }
            if open {
                ctx.request_repaint();
            }
        }
    }
    pub(in crate::app) fn edit_search(&mut self, ctx: &Context, edit: Edit) -> bool {
        match self.persist_library_edit(ctx, edit) {
            Ok(()) => true,
            Err(text) => {
                if self.search.open {
                    self.search.error = Some(text);
                } else {
                    self.search_error(ctx, text);
                }
                false
            }
        }
    }
    pub(super) fn persist_library_edit(
        &mut self,
        ctx: &Context,
        edit: Edit,
    ) -> Result<(), &'static str> {
        let s = self.state.locale.strings();
        let history = matches!(
            edit,
            Edit::History { .. } | Edit::ClearHistory | Edit::DeleteHistory(_)
        );
        let result = self
            .files
            .searches
            .apply_linked(edit, &mut self.files.model.filter.state);
        if let Err(error) = result {
            let text = match error {
                EditError::InvalidExpression(_) | EditError::Lint(_) => s.query_syntax_error_title,
                EditError::InvalidName => s.err_invalid_input,
                EditError::DuplicateName => s.library_name_taken,
                EditError::DuplicateFilter => s.library_filter_exists,
                EditError::DuplicateBookmark => s.library_bookmark_exists,
                _ => s.library_error,
            };
            return Err(text);
        }
        if matches!(result, Ok(true)) {
            self.files.discard_pending_history();
            if let Err(error) = self.files.query() {
                self.error(ctx, &error);
            } else {
                self.files.history_edited(ctx);
            }
        }
        if history {
            self.files.discard_pending_history();
            crate::panels::search::autocomplete_dismiss(ctx);
        }
        ctx.request_repaint();
        Ok(())
    }
}

#[cfg(test)]
mod tests;
