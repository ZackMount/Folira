use super::{
    Definition, Draft, Edit, Focus, Icon, Model, Strings, Ui, Window, c, description, palette,
};
use crate::unified;
use egui::{Align, Layout, UiBuilder, vec2};
use ui_kit::theme::{Space, TextRole};

pub(super) fn field_warning(ui: &mut Ui, warning: Option<&str>, animate: bool) {
    c::animated_rows(
        ui,
        "field-note",
        warning.into_iter().map(|_| ()),
        animate,
        |ui, _| {
            if let Some(message) = warning {
                c::wrap_caption(ui, message, palette(ui.ctx()).red);
            }
        },
    );
}

impl Window {
    pub(super) fn editor_heading(&self, s: &Strings) -> Option<(Icon, &'static str)> {
        Some(match self.draft.as_ref()? {
            Draft::Bookmark { id: Some(_), .. } => (Icon::Bookmark, s.edit_bookmark),
            Draft::Bookmark { id: None, .. } => (Icon::Bookmark, s.save_search),
            Draft::Filter(Some(_)) => (Icon::Filter, s.edit_filter),
            Draft::Filter(None) if self.origin == super::EditOrigin::Advanced => {
                (Icon::Filter, s.adv_save_filter)
            }
            Draft::Filter(None) => (Icon::Filter, s.new_filter),
        })
    }

    pub(super) fn editor(
        &mut self,
        ui: &mut Ui,
        library: &super::Library,
        model: &Model,
        s: &Strings,
    ) -> Option<Edit> {
        let area = ui.available_rect_before_wrap();
        let margin = ((area.width() - 640.) * 0.5).max(Space::XL);
        let button = c::ButtonSpec::default();
        let buttons = button.width(ui.ctx(), s.cancel)
            + c::ButtonSpec::variant(c::Variant::Primary).width(ui.ctx(), s.save_item);
        let replace = matches!(self.draft, Some(Draft::Bookmark { id: Some(_), .. }));
        let wrap = replace
            && buttons + button.width(ui.ctx(), s.replace_search) + Space::MD * 2.
                > area.width() - 2. * margin;
        let row = button
            .height(ui.ctx())
            .max(c::ButtonSpec::variant(c::Variant::Primary).height(ui.ctx()));
        let footer_height = 1. + Space::MD * 2. + row + if wrap { row + Space::SM } else { 0. };
        let (body, footer) =
            area.split_top_bottom_at_y((area.bottom() - footer_height).max(area.top()));
        // Keep actions visible while the editor scrolls. A draft inherits the
        // current window height instead of driving a second resize from its own fill.
        let mut form = ui.new_child(
            UiBuilder::new()
                .id_salt("library-form")
                .max_rect(body.shrink2(vec2(margin - Space::XL, 0.)))
                .layout(Layout::top_down(Align::Min)),
        );
        form.set_clip_rect(body.intersect(ui.clip_rect()));
        let valid = c::form_scroll(&mut form, self.painted_draft != Some(self.draft_id), |ui| {
            ui.spacing_mut().item_spacing.y = Space::SM;
            ui.add_space(Space::MD);
            self.fields(ui, library, s, body.bottom() - Space::LG)
        });
        let mut actions = ui.new_child(
            UiBuilder::new()
                .id_salt("editor-actions")
                .max_rect(footer.shrink2(vec2(margin, 0.)))
                .layout(Layout::top_down(Align::Min)),
        );
        actions.set_clip_rect(footer.intersect(ui.clip_rect()));
        actions.spacing_mut().item_spacing = vec2(Space::MD, Space::MD);
        c::setup::divider(&mut actions);
        actions.spacing_mut().item_spacing.y = Space::SM;
        self.painted_draft = Some(self.draft_id);
        let change = self.editor_buttons(&mut actions, library, model, s, valid);
        ui.advance_cursor_after_rect(area);
        change
    }

    pub(super) fn field_header(&mut self, ui: &mut Ui, title: &str, s: &Strings) -> egui::Response {
        let spec = c::ButtonSpec {
            icon: Some(Icon::Sliders),
            size: c::Size::Sm,
            ..Default::default()
        };
        let width = ui.available_width();
        let h = spec.height(ui.ctx());
        let caption = ui_kit::text::measure_line(ui.ctx(), title, TextRole::Body, true)
            .width_pt
            .ceil();
        let button = spec.width(ui.ctx(), s.adv_edit);
        let tight = width < caption + button + Space::MD;
        let w = if tight { ui_kit::theme::BUTTON } else { button };
        ui.allocate_ui_with_layout(vec2(width, h), Layout::left_to_right(Align::Center), |ui| {
            let label = ui
                .allocate_ui_with_layout(
                    vec2((width - w - Space::MD).max(1.), h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui_kit::text::truncate_label_role(
                            ui,
                            title,
                            TextRole::Body,
                            true,
                            palette(ui.ctx()).text,
                        )
                    },
                )
                .inner;
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let res = if tight {
                    c::icon_button(ui, Icon::Sliders, s.adv_edit, false)
                } else {
                    c::button(ui, s.adv_edit, spec)
                };
                if self.control(ui, Focus::Visual, &res) {
                    self.visual = self.visual_request();
                }
            });
            label
        })
        .inner
    }

    fn fields(&mut self, ui: &mut Ui, library: &super::Library, s: &Strings, bottom: f32) -> bool {
        let filter = matches!(self.draft, Some(Draft::Filter(_)));
        c::strong(ui, s.name);
        let name = c::text_input(
            ui,
            &mut self.name,
            c::TextInputSpec {
                placeholder: if filter { s.new_filter } else { s.save_search },
                ..c::TextInputSpec::new(("definition-name", self.draft_id))
            },
        );
        if name.changed() {
            self.error = None;
        }
        let select_name = self.focus == Focus::Name && !name.has_focus();
        self.field(&name, Focus::Name);
        if select_name
            && name.has_focus()
            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), name.id)
        {
            state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(self.name.chars().count()),
                )));
            state.store(ui.ctx(), name.id);
        }
        ui.push_id("name-note", |ui| {
            field_warning(ui, self.error, self.painted_draft == Some(self.draft_id));
        });
        ui.add_space(Space::SM);
        let mut valid = !self.name.trim().is_empty();
        if filter {
            valid &= self.expression(ui, s, library, bottom);
            self.show_original(ui, library, s);
        } else {
            self.field_header(ui, s.search, s);
            let Some(Draft::Bookmark { id, state, .. }) = &self.draft else {
                return false;
            };
            let (details, rules) = super::super::bookmark_summary(state, s);
            let card = c::surface(ui, c::SurfaceKind::Inset, ui_kit::theme::Space::LG, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = ui_kit::theme::Space::SM;
                let p = palette(ui.ctx());
                if !rules.is_empty() {
                    c::wrap_label(ui, &rules, p.text);
                }
                c::wrap_caption(ui, &details, p.subtext);
            });
            c::tooltip(
                card.response,
                super::super::saved_details(state, s, true, true),
            );
            if id.is_none() && !state.valid_query() {
                valid = false;
                c::wrap_caption(ui, s.query_syntax_error_title, palette(ui.ctx()).red);
            }
        }
        valid
    }
    fn editor_buttons(
        &mut self,
        ui: &mut Ui,
        library: &super::Library,
        model: &Model,
        s: &Strings,
        valid: bool,
    ) -> Option<Edit> {
        let mut replace = false;
        let mut cancel = false;
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let save = ui
            .allocate_ui_with_layout(
                egui::vec2(ui.available_width(), 0.),
                layout.with_main_wrap(true),
                |ui| {
                    let save = c::button(
                        ui,
                        s.save_item,
                        c::ButtonSpec {
                            variant: c::Variant::Primary,
                            enabled: valid,
                            ..Default::default()
                        },
                    );
                    let save = self.control(ui, Focus::Save, &save)
                        || self.chosen(Focus::Name)
                        || self.chosen(Focus::Expression);
                    let cancel_btn = c::secondary(ui, s.cancel);
                    cancel = self.control(ui, Focus::Cancel, &cancel_btn);
                    if matches!(self.draft, Some(Draft::Bookmark { id: Some(_), .. })) {
                        let enabled = valid && model.filter.state.valid_query();
                        let replace_btn = c::tooltip(
                            c::button(
                                ui,
                                s.replace_search,
                                c::ButtonSpec {
                                    enabled,
                                    ..Default::default()
                                },
                            ),
                            description(&model.filter.state, s),
                        );
                        replace = self.control(ui, Focus::Replace, &replace_btn) && enabled;
                    }
                    save
                },
            )
            .inner;
        if cancel {
            self.focus = Focus::Content;
            self.draft = None;
            self.reveal_cursor = true;
            self.error = None;
            return None;
        }
        if !valid || !(save || replace) {
            return None;
        }
        let edit = self.editor_change(library, model, s, replace);
        if edit.is_none() {
            ui.ctx().request_repaint();
        }
        edit
    }
    fn editor_change(
        &mut self,
        library: &super::Library,
        model: &Model,
        s: &Strings,
        replace: bool,
    ) -> Option<Edit> {
        let mut name = self.name.trim().to_owned();
        let draft = self.draft.as_ref()?;
        if let Draft::Filter(id) = draft {
            if let Some(f) = library.filters().iter().find(|f| Some(f.id) == *id)
                && name == super::filter_name(f, s)
            {
                name.clone_from(&f.name);
            }
            let key = unified::name_key(&name);
            if library
                .filters()
                .iter()
                .any(|f| Some(f.id) != *id && unified::name_key(super::filter_name(f, s)) == key)
            {
                self.error = Some(s.library_name_taken);
                if self.focus != Focus::Name {
                    self.start_editor();
                }
                return None;
            }
        }
        Some(match draft {
            Draft::Filter(Some(id)) => Edit::UpdateFilter(Definition {
                preset: None,
                id: *id,
                name,
                expression: self.expr.clone(),
            }),
            Draft::Filter(None) => Edit::CreateFilter {
                name,
                expression: self.expr.clone(),
            },
            Draft::Bookmark { id: Some(id), .. } if replace => Edit::ReplaceBookmark {
                id: *id,
                name,
                state: model.filter.state.clone(),
            },
            Draft::Bookmark {
                id: Some(id),
                state,
            } if library
                .bookmark(*id)
                .is_ok_and(|saved| saved != state.as_ref()) =>
            {
                Edit::ReplaceBookmark {
                    id: *id,
                    name,
                    state: (**state).clone(),
                }
            }
            Draft::Bookmark { id: Some(id), .. } => Edit::RenameBookmark(*id, name),
            Draft::Bookmark { id: None, state } => Edit::CreateBookmark {
                name,
                state: (**state).clone(),
            },
        })
    }
}

impl Window {
    pub(in crate::app::search) fn visual_request(&self) -> Option<super::super::advanced::Request> {
        use super::super::advanced::Request;
        Some(match self.draft.as_ref()? {
            Draft::Filter(_) => Request::Filter(self.draft_id, self.expr.clone()),
            Draft::Bookmark { state, .. } => Request::Bookmark(self.draft_id, (**state).clone()),
        })
    }
    pub(in crate::app::search) fn busy(&self) -> bool {
        self.open && (self.draft.is_some() || self.confirm.is_some())
    }
    pub(in crate::app::search) fn owns_editor(&self, id: u64) -> bool {
        self.open && self.draft.is_some() && self.draft_id == id
    }
    pub(in crate::app::search) fn draft_matches(
        &self,
        id: u64,
        start: &unified::SearchState,
    ) -> bool {
        self.owns_editor(id)
            && match &self.draft {
                Some(Draft::Filter(_)) => self.expr == start.advanced,
                Some(Draft::Bookmark { state, .. }) => **state == *start,
                None => false,
            }
    }
    pub(in crate::app::search) fn finish_visual(
        &mut self,
        id: u64,
        start: &unified::SearchState,
        valid: &unified::advanced::Validation,
    ) -> bool {
        if !self.draft_matches(id, start) {
            return false;
        }
        match self.draft.as_mut().expect("validated editor") {
            Draft::Filter(_) => self.expr.clone_from(&valid.expression),
            Draft::Bookmark { state, .. } => **state = valid.state.clone(),
        }
        self.error = None;
        self.start_editor();
        true
    }
    pub(in crate::app::search) fn propose_bookmark(
        &mut self,
        state: &unified::SearchState,
        lib: &unified::Library,
        s: &Strings,
    ) {
        self.open = true;
        self.switch(super::Page::Bookmarks);
        self.bookmark(state, lib, s);
        self.origin = super::EditOrigin::Advanced;
    }
    pub(in crate::app::search) fn propose_filter(
        &mut self,
        expr: &str,
        lib: &unified::Library,
        s: &Strings,
    ) {
        self.open = true;
        self.switch(super::Page::Filters);
        if let Some(index) = lib.filter_with_expression(expr) {
            self.cursor = index;
            let entry = &lib.filters()[index];
            self.start(
                Draft::Filter(Some(entry.id)),
                super::filter_name(entry, s).into(),
                entry.expression.clone(),
            );
        } else {
            self.start(Draft::Filter(None), String::new(), expr.into());
        }
        self.origin = super::EditOrigin::Advanced;
    }
}

impl Window {
    pub(in crate::app::search) fn save_page(
        &mut self,
        ui: &mut Ui,
        library: &unified::Library,
        model: &Model,
        s: &Strings,
    ) -> Option<super::super::advanced::pages::Action> {
        use super::super::advanced::pages::Action;
        let mut open = true;
        self.handle_keys(ui, library, &mut open);
        let Some((icon, title)) = self.editor_heading(s) else {
            return Some(Action::Back);
        };
        let edit = c::page_card(
            ui,
            ui.id().with("naming"),
            ui.available_size(),
            None,
            icon,
            title,
            |ui| self.editor(ui, library, model, s),
        );
        if !open || self.draft.is_none() {
            return Some(Action::Back);
        }
        self.visual
            .take()
            .map(Action::Visual)
            .or_else(|| edit.map(Action::Save))
    }
}
