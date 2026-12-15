use super::{
    Definition, Draft, Edit, Focus, Icon, Model, Strings, Ui, Window, c, description, palette,
};
use crate::{panels::search_lint, unified};
use fs_query::complete::{apply_completion, complete};
impl Window {
    pub(super) fn editor(
        &mut self,
        ui: &mut Ui,
        library: &super::Library,
        model: &Model,
        s: &Strings,
    ) -> Option<Edit> {
        let filter = matches!(self.draft, Some(Draft::Filter(_)));
        if matches!(self.draft, Some(Draft::Bookmark { id: Some(_), .. })) {
            c::strong(ui, s.edit_bookmark);
        }
        c::small(ui, s.name);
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
            valid &= self.expression(ui, s);
        } else if let Some(Draft::Bookmark { id, state, .. }) = &self.draft {
            c::small(ui, s.search);
            let text = description(state, s);
            c::tooltip(c::truncate_label(ui, &text, palette(ui.ctx()).text), &text);
            if id.is_none() && !state.valid_query() {
                valid = false;
                c::wrap_caption(ui, s.query_syntax_error_title, palette(ui.ctx()).red);
            }
        }
        let mut replace = false;
        let mut cancel = false;
        let save = ui
            .horizontal_wrapped(|ui| {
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
                let cancel_btn = c::ghost(ui, s.cancel);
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
            })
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
        self.editor_change(library, model, s, replace)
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
                return None;
            }
        }
        Some(match draft {
            Draft::Filter(Some(id)) => Edit::UpdateFilter(Definition {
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
            Draft::Bookmark { id: Some(id), .. } => Edit::RenameBookmark(*id, name),
            Draft::Bookmark {
                id: None, state, ..
            } => Edit::CreateBookmark {
                name,
                state: (**state).clone(),
            },
        })
    }
    fn expression(&mut self, ui: &mut Ui, s: &Strings) -> bool {
        c::small(ui, s.query_expression);
        let report = unified::diagnose(&self.expr);
        let edit = c::text_input(
            ui,
            &mut self.expr,
            c::TextInputSpec {
                monospace: true,
                placeholder: "ext:dmg;iso;img",
                highlights: &search_lint::input_highlights(&report),
                border_tone: search_lint::border_tone(&report),
                ..c::TextInputSpec::new(("definition-query", self.draft_id))
            },
        );

        if edit.changed() {
            self.error = None;
        }
        self.field(&edit, Focus::Expression);
        if let Some(d) = report.diagnostics.first() {
            c::wrap_caption(
                ui,
                search_lint::format_diagnostic_message(&d.kind, s),
                palette(ui.ctx()).red,
            );
        }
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
        c::tooltip(
            c::small(ui, s.help_title),
            format!(
                "{}\n{}\n{}\n{}",
                s.help_ext_k, s.help_logic_k, s.help_size_k, s.help_path_k
            ),
        );
        !self.expr.trim().is_empty() && !report.has_errors()
    }
}
