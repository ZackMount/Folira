use super::{
    Definition, Draft, Edit, Focus, Icon, Model, Strings, Ui, Window, c, description, palette,
};
use crate::{panels::search_lint, unified};
use fs_query::complete::{apply_completion, complete};
fn save_field_label(ui: &mut Ui, label: &str, warning: Option<&str>) -> egui::Response {
    let role = ui_kit::theme::TextRole::Caption;
    let height = ui_kit::text::line_height(ui.ctx(), role, false).max(18.);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), height),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            let res = c::small(ui, label);
            c::animated_inline(ui, "validation", warning, |ui| {
                if let Some(message) = warning {
                    let clipped = ui_kit::text::measure_line(ui.ctx(), message, role, false)
                        .width_pt
                        > ui.available_width();
                    let note = ui_kit::text::truncate_label_role(
                        ui,
                        message,
                        role,
                        false,
                        palette(ui.ctx()).red,
                    );
                    if clipped {
                        c::tooltip(note, message);
                    }
                }
            });
            res
        },
    )
    .inner
}
impl Window {
    pub(super) fn editor(
        &mut self,
        ui: &mut Ui,
        library: &super::Library,
        model: &Model,
        s: &Strings,
    ) -> Option<Edit> {
        let room = ui.available_height();
        c::page_scroll(ui, |ui| {
            let space = ui_kit::theme::Space::LG;
            ui.spacing_mut().item_spacing.y = space;
            let row = c::ButtonSpec::default().height(ui.ctx());
            let needed = if self.page == super::Page::Filters {
                row * 8. + space * 6.
            } else {
                row * 7. + space * 5.
            };
            ui.add_space(((room - needed) * 0.42).max(0.));
            ui.horizontal_top(|ui| {
                let margin = ((ui.available_width() - 580.) * 0.5).max(0.);
                ui.add_space(margin);
                let form = ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - margin).max(1.));
                    let valid = self.fields(ui, library, s);
                    self.editor_buttons(ui, library, model, s, valid)
                });
                self.content_height = form.response.rect.height();
                form.inner
            })
            .inner
        })
    }
    fn fields(&mut self, ui: &mut Ui, library: &super::Library, s: &Strings) -> bool {
        let filter = matches!(self.draft, Some(Draft::Filter(_)));
        if self.origin != super::EditOrigin::Advanced
            && matches!(self.draft, Some(Draft::Bookmark { id: Some(_), .. }))
        {
            c::strong(ui, s.edit_bookmark);
        }
        save_field_label(ui, s.name, self.error);
        let name = c::text_input(
            ui,
            &mut self.name,
            c::TextInputSpec {
                leading_icon: Some(if filter { Icon::Filter } else { Icon::Bookmark }),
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
        let mut valid = !self.name.trim().is_empty();
        if filter {
            valid &= self.expression(ui, s, library);
            self.show_original(ui, library, s);
        } else if let Some(Draft::Bookmark { id, state, .. }) = &self.draft {
            c::small(ui, s.search);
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
        let visual = c::button(
            ui,
            s.adv_edit,
            c::ButtonSpec {
                icon: Some(Icon::Sliders),
                ..Default::default()
            },
        );
        if self.control(ui, Focus::Visual, &visual) {
            self.visual = self.visual_request();
        }
        let mut replace = false;
        let mut cancel = false;
        c::setup::divider(ui);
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
    pub(super) fn original(&self, lib: &super::Library) -> Option<&'static str> {
        let Draft::Filter(Some(id)) = self.draft.as_ref()? else {
            return None;
        };
        lib.definition(*id)?.original_expression()
    }

    fn show_original(&mut self, ui: &mut Ui, lib: &super::Library, s: &Strings) {
        let original = self.original(lib).filter(|&v| v != self.expr);
        let mut restore = false;
        c::animated_rows(
            ui,
            "default-expression",
            original.into_iter(),
            true,
            |ui, _| {
                let source = original.expect("changed built-in");
                c::surface(ui, c::SurfaceKind::Inset, ui_kit::theme::Space::SM, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = ui_kit::theme::Space::XS;
                    ui.horizontal_wrapped(|ui| {
                        c::small(ui, s.original_expression);
                        let reset = c::secondary(ui, s.restore_expression);
                        if ui.is_enabled() && self.control(ui, Focus::RestoreExpression, &reset) {
                            restore = true;
                        }
                    });
                    ui_kit::text::wrap_label_role(
                        ui,
                        source,
                        ui_kit::theme::TextRole::MonoSmall,
                        false,
                        palette(ui.ctx()).subtext,
                    );
                });
            },
        );
        if restore && let Some(expr) = original {
            expr.clone_into(&mut self.expr);
            self.error = None;
            self.move_focus(ui.ctx(), Focus::Expression);
        }
    }
    fn expression(&mut self, ui: &mut Ui, s: &Strings, library: &super::Library) -> bool {
        let mut report = unified::diagnose(&self.expr);
        let warning = report
            .diagnostics
            .first()
            .map(|d| search_lint::format_diagnostic_message(&d.kind, s));
        let title = if self.original(library) == Some(self.expr.as_str()) {
            s.original_expression
        } else {
            s.query_expression
        };
        let label = save_field_label(ui, title, warning.as_deref());
        c::tooltip(
            label,
            format!(
                "{}\n{}\n{}\n{}",
                s.help_ext_k, s.help_logic_k, s.help_size_k, s.help_path_k
            ),
        );
        let row =
            ui_kit::text::line_height(ui.ctx(), ui_kit::theme::TextRole::Mono, false).ceil() + 2.;
        let edit = c::text_area(
            ui,
            &mut self.expr,
            c::TextAreaSpec {
                max_height: row * 4.,
                min_rows: 3,
                highlights: &search_lint::input_highlights(&report),
                border_tone: search_lint::border_tone(&report),
                ..c::TextAreaSpec::new(("definition-query", self.draft_id))
            },
        );
        if edit.changed() {
            report = unified::diagnose(&self.expr);
            self.error = None;
        }
        self.field(&edit, Focus::Expression);
        if edit.has_focus()
            && let Some(menu) = complete(
                &self.expr,
                egui::TextEdit::load_state(ui.ctx(), edit.id)
                    .and_then(|state| state.cursor.char_range())
                    .and_then(|range| {
                        self.expr
                            .char_indices()
                            .nth(range.primary.index)
                            .map(|(i, _)| i)
                    })
                    .unwrap_or(self.expr.len()),
                fs_query::parser::Options::default(),
                &["pdf", "heic", "dmg", "zip", "mp4"],
            )
        {
            ui.horizontal_wrapped(|ui| {
                for item in menu.items.iter().take(5) {
                    if c::pill(ui, &item.label, false).clicked() {
                        self.expr =
                            apply_completion(&self.expr, menu.replace_range.clone(), item).0;
                        edit.request_focus();
                    }
                }
            });
        }
        !self.expr.trim().is_empty() && !report.has_errors()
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
        let (icon, title) = match self.draft {
            Some(Draft::Bookmark { id: Some(_), .. }) => (Icon::Bookmark, s.edit_bookmark),
            Some(Draft::Bookmark { id: None, .. }) => (Icon::Bookmark, s.save_search),
            Some(Draft::Filter(Some(_))) => (Icon::Filter, s.edit_item),
            Some(Draft::Filter(None)) => (Icon::Filter, s.adv_save_filter),
            None => return Some(Action::Back),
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
