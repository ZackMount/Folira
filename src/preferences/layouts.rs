use super::nav::PrefsNav;
use super::spotlight::SettingTarget as ST;
use super::{Edit, LayoutEdit, Settings};
use crate::commands::workspace_name;
use egui::{Align, Layout, Ui};
use std::collections::BTreeSet;
use ui_kit::{
    components as c,
    theme::palette,
    tokens::{Radius, Space, Tone},
};

#[derive(Default)]
pub struct LayoutManager {
    selected: BTreeSet<usize>,
    rename_idx: Option<usize>,
    rename_draft: String,
    focus_rename: bool,
}

impl LayoutManager {
    pub fn is_renaming(&self) -> bool {
        self.rename_idx.is_some()
    }

    pub fn cancel_rename(&mut self) {
        self.rename_idx = None;
        self.focus_rename = false;
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let p = palette(ui.ctx());
        let count = state.tiles.len();
        self.selected.retain(|&i| i < count);
        if self.rename_idx.is_some_and(|i| i >= count) {
            self.rename_idx = None;
        }

        nav.spot_row(ui, ST::LayoutsToolbar, |ui, nav| {
            self.toolbar(ui, s, count, nav, edits);
        });
        ui.add_space(Space::MD);

        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            for i in 0..count {
                let row_rect = self.workspace_row(ui, state, i, count, nav, edits);
                nav.mark_spotlight(ui, ST::LayoutsWorkspace(i), row_rect);
                if i + 1 < count {
                    ui.painter().line_segment(
                        [row_rect.left_bottom(), row_rect.right_bottom()],
                        (1_f32, p.surface0.gamma_multiply(0.7)),
                    );
                }
            }
        });

        ui.add_space(Space::MD);
        nav.spot_row(ui, ST::LayoutsRestore, |ui, nav| {
            self.restore_card(ui, s, nav, edits);
        });
    }

    fn toolbar(
        &self,
        ui: &mut Ui,
        s: &crate::i18n::Strings,
        count: usize,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
            let add_btn = c::button(
                ui,
                s.new_workspace,
                c::ButtonSpec {
                    icon: Some(c::Icon::Plus),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Primary)
                },
            );
            if nav.click_res(ui, &add_btn, Radius::CONTROL) {
                edits.push(Edit::Layout(LayoutEdit::Add));
            }
            let export_indices: Vec<usize> = if self.selected.is_empty() {
                (0..count).collect()
            } else {
                self.selected.iter().copied().collect()
            };
            let export_btn = c::button(
                ui,
                s.export_layouts,
                c::ButtonSpec {
                    icon: Some(c::Icon::Share),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &export_btn, Radius::CONTROL) {
                edits.push(Edit::Layout(LayoutEdit::Export(export_indices)));
            }
            let append_btn = c::button(
                ui,
                s.import_append,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &append_btn, Radius::CONTROL) {
                edits.push(Edit::Layout(LayoutEdit::Import { replace: false }));
            }
            let replace_btn = c::button(
                ui,
                s.import_replace,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &replace_btn, Radius::CONTROL) {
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
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) -> egui::Rect {
        let s = state.locale.strings();
        let name = workspace_name(&state.tiles, i, s);
        let active = state.tiles.current() == i;
        let row_h = (ui_kit::text::line_height(ui.ctx(), ui_kit::tokens::TextRole::Body, false)
            .ceil()
            + 12.)
            .max(34.);
        ui.horizontal(|ui| {
            ui.set_min_height(row_h);
            ui.spacing_mut().item_spacing.x = Space::SM;
            let mut checked = self.selected.contains(&i);
            if nav.checkbox_slot(ui, &mut checked, "") {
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
                if self.focus_rename {
                    edit.request_focus();
                    self.focus_rename = false;
                }
                nav.text_slot(ui, &edit, Radius::CONTROL);
                let enter = edit.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
                let apply_btn = c::secondary(ui, s.apply);
                if (nav.click_res(ui, &apply_btn, Radius::CONTROL) || enter)
                    && !self.rename_draft.trim().is_empty()
                {
                    edits.push(Edit::Layout(LayoutEdit::Rename(
                        i,
                        self.rename_draft.trim().to_owned(),
                    )));
                    self.rename_idx = None;
                }
            } else {
                let switch_btn = c::ghost(ui, &name);
                if nav.click_res(ui, &switch_btn, Radius::CONTROL) {
                    edits.push(Edit::Layout(LayoutEdit::Switch(i)));
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                if count > 1 {
                    let del = c::icon_button_danger(ui, c::Icon::Trash, s.delete_workspace);
                    if nav.click_res(ui, &del, Radius::CONTROL) {
                        edits.push(Edit::Layout(LayoutEdit::Delete(i)));
                    }
                }
                let dup = c::icon_button(ui, c::Icon::Copy, s.duplicate_workspace, false);
                if nav.click_res(ui, &dup, Radius::CONTROL) {
                    edits.push(Edit::Layout(LayoutEdit::Duplicate(i)));
                }
                let can_down = i + 1 < count;
                let down = ui
                    .add_enabled_ui(can_down, |ui| {
                        c::icon_button(ui, c::Icon::ChevronDown, s.move_down, false)
                    })
                    .inner;
                if can_down && nav.click_res(ui, &down, Radius::CONTROL) {
                    edits.push(Edit::Layout(LayoutEdit::Move(i, i + 1)));
                }
                let can_up = i > 0;
                let up = ui
                    .add_enabled_ui(can_up, |ui| {
                        c::icon_button(ui, c::Icon::ChevronUp, s.move_up, false)
                    })
                    .inner;
                if can_up && nav.click_res(ui, &up, Radius::CONTROL) {
                    edits.push(Edit::Layout(LayoutEdit::Move(i, i - 1)));
                }
                if self.rename_idx != Some(i) {
                    let ren = c::ghost(ui, s.rename_workspace);
                    if nav.click_res(ui, &ren, Radius::CONTROL) {
                        self.rename_idx = Some(i);
                        self.rename_draft = name;
                        self.focus_rename = true;
                    }
                }
            });
        })
        .response
        .rect
    }

    fn restore_card(
        &mut self,
        ui: &mut Ui,
        s: &crate::i18n::Strings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        let p = palette(ui.ctx());
        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
            ui.set_width(ui.available_width());
            // Use `horizontal_top` so the left text block starts flush with the card's top padding
            // (avoiding `horizontal`'s 0-height center offset), then vertically center the right CTA.
            ui.horizontal_top(|ui| {
                let btn_w = (ui_kit::text::measure_line(
                    ui.ctx(),
                    s.reset,
                    ui_kit::tokens::TextRole::Body,
                    false,
                )
                .width_pt
                .ceil()
                    + 28.)
                    .max(110.);
                let text_w = (ui.available_width() - btn_w - Space::MD).max(120.);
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
                        let reset_btn = c::button(
                            ui,
                            s.reset,
                            c::ButtonSpec {
                                size: c::Size::Sm,
                                ..c::ButtonSpec::variant(c::Variant::Danger)
                            },
                        );
                        if nav.click_res(ui, &reset_btn, Radius::CONTROL) {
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
