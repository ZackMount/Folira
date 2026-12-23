use super::{Draft, Focus, Icon, Strings, Ui, Window, c, editor::field_warning, palette};
use crate::panels::search_lint;
use egui::TextBuffer;
use fs_query::complete::{apply_completion, complete};
use ui_kit::theme::{Space, TextRole};

impl Window {
    pub(super) fn original(&self, lib: &super::Library) -> Option<&'static str> {
        let Draft::Filter(Some(id)) = self.draft.as_ref()? else {
            return None;
        };
        lib.definition(*id)?.original_expression()
    }

    pub(super) fn show_original(&mut self, ui: &mut Ui, lib: &super::Library, s: &Strings) {
        let original = self.original(lib).filter(|&v| v != self.expr);
        let mut restore = false;
        c::animated_rows(
            ui,
            "default-expression",
            original.into_iter(),
            self.painted_draft == Some(self.draft_id),
            |ui, _| {
                let source = original.expect("changed built-in");
                c::surface(ui, c::SurfaceKind::Inset, ui_kit::theme::Space::SM, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = ui_kit::theme::Space::XS;
                    let spec = c::ButtonSpec {
                        size: c::Size::Sm,
                        ..Default::default()
                    };
                    let caption = ui_kit::text::measure_line(
                        ui.ctx(),
                        s.original_expression,
                        TextRole::Body,
                        false,
                    )
                    .width_pt;
                    let needs_icon =
                        caption + spec.width(ui.ctx(), s.restore_expression) + Space::MD
                            > ui.available_width();
                    c::setting_row(ui, s.original_expression, |ui| {
                        let reset = if needs_icon {
                            c::icon_button(ui, Icon::Refresh, s.restore_expression, false)
                        } else {
                            c::button(ui, s.restore_expression, spec)
                        };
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

    pub(super) fn expression(
        &mut self,
        ui: &mut Ui,
        s: &Strings,
        library: &super::Library,
        bottom: f32,
    ) -> bool {
        let mut lint =
            search_lint::cached_lint(ui, &self.expr, fs_query::parser::Options::default());
        let title = if self.original(library) == Some(self.expr.as_str()) {
            s.original_expression
        } else {
            s.query_expression
        };
        let label = self.field_header(ui, title, s);
        c::tooltip(
            label,
            format!(
                "{}\n{}\n{}\n{}",
                s.help_ext_k, s.help_logic_k, s.help_size_k, s.help_path_k
            ),
        );
        let row = ui_kit::text::line_height(ui.ctx(), TextRole::Mono, false).ceil() + 2.;
        let room =
            (bottom - ui.cursor().top() - Space::MD * 2. - ui_kit::theme::BUTTON - Space::SM)
                .max(row * 3.);
        let edit = c::text_area(
            ui,
            &mut self.expr,
            c::TextAreaSpec {
                max_height: (room * 0.65).clamp(row * 3., row * 9.),
                placeholder: s.filter_placeholder,
                min_rows: 3,
                highlights: &lint.highlights,
                border_tone: lint.border,
                ..c::TextAreaSpec::new(("definition-query", self.draft_id))
            },
        );
        if edit.changed() {
            lint = search_lint::cached_lint(ui, &self.expr, fs_query::parser::Options::default());
            self.error = None;
        }
        self.field(&edit, Focus::Expression);
        let warning = lint
            .report
            .diagnostics
            .first()
            .map(|d| search_lint::format_diagnostic_message(&d.kind, s));
        field_warning(
            ui,
            warning.as_deref(),
            self.painted_draft == Some(self.draft_id),
        );
        // egui releases the field's focus before the clicked suggestion handles mouse-up.
        let picking = edit.lost_focus() && ui.input(|i| i.pointer.primary_clicked());
        if (edit.has_focus() || picking)
            && !self.expr.is_empty()
            && let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), edit.id)
            && let Some(menu) = complete(
                &self.expr,
                state.cursor.char_range().map_or(self.expr.len(), |range| {
                    self.expr.byte_index_from_char_index(range.primary.index)
                }),
                fs_query::parser::Options::default(),
                &["pdf", "heic", "dmg", "zip", "mp4"],
            )
        {
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                for item in menu.items.iter().take(5) {
                    if c::pill(ui, &item.label, false).clicked() {
                        chosen = Some(item);
                    }
                }
            });
            if let Some(item) = chosen {
                let (value, byte) = apply_completion(&self.expr, menu.replace_range, item);
                let cursor = egui::text::CCursor::new(value[..byte].chars().count());
                state
                    .cursor
                    .set_char_range(Some(egui::text::CCursorRange::one(cursor)));
                state.store(ui.ctx(), edit.id);
                self.expr = value;
                self.error = None;
                lint =
                    search_lint::cached_lint(ui, &self.expr, fs_query::parser::Options::default());
                edit.request_focus();
            }
        }
        !self.expr.trim().is_empty() && !lint.report.has_errors()
    }
}
