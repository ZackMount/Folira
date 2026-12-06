use super::{Edit, LayoutEdit, Settings};
use crate::commands::workspace_name;
use egui::{Align, Layout, Ui};
use std::collections::BTreeSet;
use ui_kit::{
    components as c,
    theme::palette,
    tokens::{Space, Tone},
};

#[derive(Default)]
pub struct LayoutManager {
    selected: BTreeSet<usize>,
    rename_idx: Option<usize>,
    rename_draft: String,
}

impl LayoutManager {
    pub fn show(&mut self, ui: &mut Ui, state: &Settings, edits: &mut Vec<Edit>) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        let count = state.tiles.len();
        self.selected.retain(|&i| i < count);
        if self.rename_idx.is_some_and(|i| i >= count) {
            self.rename_idx = None;
        }

        self.toolbar(ui, s, count, edits);
        ui.add_space(Space::MD);

        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            for i in 0..count {
                let row_rect = self.workspace_row(ui, state, i, count, edits);
                if i + 1 < count {
                    ui.painter().line_segment(
                        [row_rect.left_bottom(), row_rect.right_bottom()],
                        (1_f32, p.surface0.gamma_multiply(0.7)),
                    );
                }
            }
        });

        ui.add_space(Space::MD);
        self.restore_card(ui, s, edits);
    }

    fn toolbar(&self, ui: &mut Ui, s: &crate::i18n::Strings, count: usize, edits: &mut Vec<Edit>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
            if c::button(
                ui,
                s.new_workspace,
                c::ButtonSpec {
                    icon: Some(c::Icon::Plus),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Primary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Layout(LayoutEdit::Add));
            }
            let export_indices: Vec<usize> = if self.selected.is_empty() {
                (0..count).collect()
            } else {
                self.selected.iter().copied().collect()
            };
            if c::button(
                ui,
                s.export_layouts,
                c::ButtonSpec {
                    icon: Some(c::Icon::Share),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Layout(LayoutEdit::Export(export_indices)));
            }
            if c::button(
                ui,
                s.import_append,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Layout(LayoutEdit::Import { replace: false }));
            }
            if c::button(
                ui,
                s.import_replace,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Layout(LayoutEdit::Import { replace: true }));
            }
        });
    }

    fn workspace_row(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        i: usize,
        count: usize,
        edits: &mut Vec<Edit>,
    ) -> egui::Rect {
        let s = state.locale.strings();
        let name = workspace_name(&state.tiles, i, s);
        let active = state.tiles.current() == i;
        ui.horizontal(|ui| {
            ui.set_min_height(34.);
            ui.spacing_mut().item_spacing.x = Space::SM;
            let mut checked = self.selected.contains(&i);
            if c::checkbox(ui, &mut checked, "").changed() {
                if checked {
                    self.selected.insert(i);
                } else {
                    self.selected.remove(&i);
                }
            }
            c::badge(
                ui,
                (i + 1).to_string(),
                if active { Tone::Accent } else { Tone::Neutral },
            );
            if self.rename_idx == Some(i) {
                let edit = c::text_input(
                    ui,
                    &mut self.rename_draft,
                    c::TextInputSpec {
                        width: 150.,
                        placeholder: s.rename_workspace,
                        ..c::TextInputSpec::new(("lm-rename", i))
                    },
                );
                let enter = edit.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
                if (c::secondary(ui, s.apply).clicked() || enter)
                    && !self.rename_draft.trim().is_empty()
                {
                    edits.push(Edit::Layout(LayoutEdit::Rename(
                        i,
                        self.rename_draft.trim().to_owned(),
                    )));
                    self.rename_idx = None;
                }
            } else if c::ghost(ui, &name).clicked() {
                edits.push(Edit::Layout(LayoutEdit::Switch(i)));
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                if count > 1
                    && c::icon_button_danger(ui, c::Icon::Trash, s.delete_workspace).clicked()
                {
                    edits.push(Edit::Layout(LayoutEdit::Delete(i)));
                }
                if c::icon_button(ui, c::Icon::Copy, s.duplicate_workspace, false).clicked() {
                    edits.push(Edit::Layout(LayoutEdit::Duplicate(i)));
                }
                if ui
                    .add_enabled_ui(i + 1 < count, |ui| {
                        c::icon_button(ui, c::Icon::ChevronDown, s.move_down, false)
                    })
                    .inner
                    .clicked()
                {
                    edits.push(Edit::Layout(LayoutEdit::Move(i, i + 1)));
                }
                if ui
                    .add_enabled_ui(i > 0, |ui| {
                        c::icon_button(ui, c::Icon::ChevronUp, s.move_up, false)
                    })
                    .inner
                    .clicked()
                {
                    edits.push(Edit::Layout(LayoutEdit::Move(i, i - 1)));
                }
                if self.rename_idx != Some(i) && c::ghost(ui, s.rename_workspace).clicked() {
                    self.rename_idx = Some(i);
                    self.rename_draft = name;
                }
            });
        })
        .response
        .rect
    }

    fn restore_card(&mut self, ui: &mut Ui, s: &crate::i18n::Strings, edits: &mut Vec<Edit>) {
        let p = palette(ui.ctx());
        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
            ui.set_width(ui.available_width());
            // Use `horizontal_top` so the left text block starts flush with the card's top padding
            // (avoiding `horizontal`'s 0-height center offset), then vertically center the right CTA.
            ui.horizontal_top(|ui| {
                let text_w = (ui.available_width() - 136.).max(160.);
                let left = ui.allocate_ui_with_layout(
                    egui::vec2(text_w, 0.),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.spacing_mut().item_spacing.y = Space::XS;
                        c::strong(ui, s.reset);
                        c::wrap_caption(ui, s.restore_defaults_hint, p.subtext);
                    },
                );
                let row_h = left.response.rect.height().max(26.);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), row_h),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if c::button(
                            ui,
                            s.reset,
                            c::ButtonSpec {
                                size: c::Size::Sm,
                                ..c::ButtonSpec::variant(c::Variant::Danger)
                            },
                        )
                        .clicked()
                        {
                            self.selected.clear();
                            self.rename_idx = None;
                            edits.push(Edit::Command(crate::commands::Command::Reset));
                        }
                    },
                );
            });
        });
    }
}
