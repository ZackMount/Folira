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
    selected: BTreeSet<u64>,
    renaming: Option<u64>,
    last_pass: Option<u64>,
    rename_draft: String,
    focus_rename: bool,
}

impl LayoutManager {
    pub fn is_renaming(&self) -> bool {
        self.renaming.is_some()
    }

    pub fn cancel_rename(&mut self) {
        self.renaming = None;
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
        let keys: Vec<_> = state.tiles.space_keys().collect();
        self.selected.retain(|id| keys.contains(id));
        if self.renaming.is_some_and(|id| !keys.contains(&id)) {
            self.cancel_rename();
        }
        let pass = ui.ctx().cumulative_pass_nr();
        let continuous = self
            .last_pass
            .replace(pass)
            .is_some_and(|prev| pass.saturating_sub(prev) <= 1);

        nav.spot_row(ui, ST::LayoutsToolbar, |ui, nav| {
            self.toolbar(ui, s, &keys, nav, edits);
        });
        ui.add_space(Space::MD);

        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.;
            c::animated_rows(
                ui,
                "layout-rows",
                keys.iter().copied(),
                continuous,
                |ui, i| {
                    let row_rect = self.workspace_row(ui, state, i, keys[i], nav, edits);
                    nav.mark_spotlight(ui, ST::LayoutsWorkspace(i), row_rect);
                    if i + 1 < keys.len() {
                        ui.painter().line_segment(
                            [row_rect.left_bottom(), row_rect.right_bottom()],
                            (1_f32, p.surface0.gamma_multiply(0.7)),
                        );
                    }
                },
            );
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
        keys: &[u64],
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
                let export_indices = keys
                    .iter()
                    .enumerate()
                    .filter(|(_, key)| self.selected.is_empty() || self.selected.contains(*key))
                    .map(|(i, _)| i)
                    .collect();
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

    fn edit_name(
        &mut self,
        ui: &mut Ui,
        s: &crate::i18n::Strings,
        (i, key): (usize, u64),
        width: f32,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        let text_width = c::ButtonSpec::default().width(ui.ctx(), s.apply);
        let compact = width - text_width - Space::SM < 64.;
        let apply_width = if compact {
            ui_kit::tokens::BUTTON
        } else {
            text_width
        };
        let edit = c::text_input(
            ui,
            &mut self.rename_draft,
            c::TextInputSpec {
                width: (width - apply_width - Space::SM).min(150.),
                placeholder: s.rename_workspace,
                ..c::TextInputSpec::new(("lm-rename", key))
            },
        );
        if self.focus_rename {
            edit.request_focus();
            self.focus_rename = false;
        }
        nav.text_slot(ui, &edit, Radius::CONTROL);
        let enter = edit.lost_focus() && ui.input(|inp| inp.key_pressed(egui::Key::Enter));
        let apply_btn = if compact {
            c::icon_button(ui, c::Icon::Check, s.apply, false)
        } else {
            c::secondary(ui, s.apply)
        };
        if (nav.click_res(ui, &apply_btn, Radius::CONTROL) || enter)
            && !self.rename_draft.trim().is_empty()
        {
            edits.push(Edit::Layout(LayoutEdit::Rename(
                i,
                self.rename_draft.trim().to_owned(),
            )));
            self.cancel_rename();
        }
    }

    fn workspace_row(
        &mut self,
        ui: &mut Ui,
        state: &Settings,
        i: usize,
        key: u64,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) -> egui::Rect {
        let s = state.locale.strings();
        let count = state.tiles.len();
        let name = workspace_name(&state.tiles, i, s);
        let active = state.tiles.current() == i;
        let row_h = (ui_kit::text::line_height(ui.ctx(), ui_kit::tokens::TextRole::Body, false)
            .ceil()
            + 12.)
            .max(34.);
        ui.horizontal(|ui| {
            ui.set_min_height(row_h);
            ui.spacing_mut().item_spacing.x = Space::SM;
            let mut checked = self.selected.contains(&key);
            if nav.checkbox_slot(ui, &mut checked, "") {
                if checked {
                    self.selected.insert(key);
                } else {
                    self.selected.remove(&key);
                }
            }
            c::badge(
                ui,
                (i + 1).to_string(),
                if active { Tone::Accent } else { Tone::Neutral },
            );
            let editing = self.renaming == Some(key);
            let buttons = if count > 1 { 4. } else { 3. };
            let room = ui.available_width() - buttons * (ui_kit::tokens::BUTTON + 2.) - Space::SM;
            let rename =
                c::ButtonSpec::variant(c::Variant::Ghost).width(ui.ctx(), s.rename_workspace);
            let compact = room - rename < 64.;
            if editing {
                self.edit_name(ui, s, (i, key), room, nav, edits);
            } else {
                let name_w = (room
                    - if compact {
                        ui_kit::tokens::BUTTON
                    } else {
                        rename
                    })
                .max(1.);
                let switch_btn = ui
                    .allocate_ui_with_layout(
                        egui::vec2(name_w, row_h),
                        Layout::left_to_right(Align::Center),
                        |ui| c::ghost(ui, &name),
                    )
                    .inner;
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
                if !editing {
                    let ren = if compact {
                        c::icon_button(ui, c::Icon::Edit, s.rename_workspace, false)
                    } else {
                        c::ghost(ui, s.rename_workspace)
                    };
                    if nav.click_res(ui, &ren, Radius::CONTROL) {
                        self.renaming = Some(key);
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
                            self.renaming = None;
                            edits.push(Edit::Command(crate::commands::Command::Reset));
                        }
                    },
                );
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preferences::{Page, nav::PrefsZone};
    use egui::{Context, Event, Key, Modifiers, PointerButton, Pos2, Rect};
    use ui_kit::tokens::{self, Look, Palette};

    fn draw(
        ctx: &Context,
        state: &Settings,
        manager: &mut LayoutManager,
        nav: &mut PrefsNav,
        time: f64,
        events: Vec<Event>,
    ) -> (f32, Vec<Edit>) {
        let mut edits = vec![];
        let mut page = Page::Layouts;
        let mut height = 0.;
        drop(ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(660., 720.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                assert!(!nav.begin_frame(ctx, &mut page, false, false, || {}));
                egui::CentralPanel::default().show(ctx, |ui| {
                    height = ui
                        .scope(|ui| manager.show(ui, state, nav, &mut edits))
                        .response
                        .rect
                        .height();
                });
                nav.end_frame();
            },
        ));
        (height, edits)
    }

    fn enter() -> Vec<Event> {
        vec![Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }]
    }

    #[test]
    fn add_and_delete_move_the_footer_but_only_live_rows_accept_input() {
        for reduced in [false, true] {
            let ctx = Context::default();
            let look = Look {
                reduce_motion: reduced,
                ..Look::default()
            };
            tokens::apply(&ctx, look, Palette::new(false, look.accent));
            let mut state = Settings::default();
            let mut manager = LayoutManager::default();
            let mut nav = PrefsNav::default();
            let mut tick = |state: &Settings, nav: &mut PrefsNav, time: f64, events| {
                draw(&ctx, state, &mut manager, nav, time, events)
            };
            let (base, _) = tick(&state, &mut nav, 0., vec![]);
            let base_count = nav.last_slot_rects().len();
            nav.zone = PrefsZone::Content(0);
            let (_, edits) = tick(&state, &mut nav, 0.1, enter());
            assert!(matches!(edits.as_slice(), [Edit::Layout(LayoutEdit::Add)]));
            let added = state.tiles.add_space("Example".into(), None, None);
            tick(&state, &mut nav, 0.2, vec![]);
            let (entering, _) = tick(&state, &mut nav, 0.246, vec![]);
            let (expanded, _) = tick(&state, &mut nav, 1., vec![]);
            assert!(expanded >= base + 33.);
            assert_eq!(base < entering && entering < expanded, !reduced);
            let controls = nav.last_slot_rects();
            let delete = controls
                .iter()
                .filter(|r| r.center().y < controls.last().unwrap().top())
                .max_by_key(|r| (r.center().y.round() as i32, r.center().x.round() as i32))
                .unwrap()
                .center();
            let pointer = |pressed| Event::PointerButton {
                pos: delete,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            tick(
                &state,
                &mut nav,
                1.01,
                vec![Event::PointerMoved(delete), pointer(true)],
            );
            let (_, edits) = tick(&state, &mut nav, 1.02, vec![pointer(false)]);
            assert!(matches!(edits.as_slice(), [Edit::Layout(LayoutEdit::Delete(i))] if *i==added));
            assert!(state.tiles.remove_space(added));
            tick(&state, &mut nav, 1.03, vec![]);
            let (exiting, edits) = tick(&state, &mut nav, 1.076, vec![]);
            assert!(edits.is_empty());
            assert_eq!(nav.last_slot_rects().len(), base_count);
            assert_eq!(base < exiting && exiting < expanded, !reduced);
            let (final_h, _) = tick(&state, &mut nav, 2., vec![]);
            assert!((final_h - base).abs() < 0.5);
        }
    }

    #[test]
    fn selection_and_pending_rename_follow_layouts_across_moves_and_deletion() {
        let ctx = Context::default();
        let look = Look::default();
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        let mut state = Settings::default();
        let key = state.tiles.space_keys().next().unwrap();
        let mut manager = LayoutManager {
            selected: BTreeSet::from([key]),
            renaming: Some(key),
            rename_draft: "Example".into(),
            ..Default::default()
        };
        let mut nav = PrefsNav::default();
        draw(&ctx, &state, &mut manager, &mut nav, 0., vec![]);
        assert!(state.tiles.move_space(0, 2));
        nav.zone = PrefsZone::Content(1);
        let (_, edits) = draw(&ctx, &state, &mut manager, &mut nav, 0.1, enter());
        assert!(matches!(edits.as_slice(), [Edit::Layout(LayoutEdit::Export(ids))] if ids == &[2]));
        assert_eq!(manager.renaming, Some(key));
        assert!(state.tiles.remove_space(2));
        draw(&ctx, &state, &mut manager, &mut nav, 0.2, vec![]);
        assert!(!manager.is_renaming());
        assert!(manager.selected.is_empty());
    }

    #[test]
    fn long_layout_names_leave_actions_and_focus_rings_inside_the_card() {
        use crate::i18n::{Language, Locale};
        let ctx = Context::default();
        let look = Look {
            reduce_motion: true,
            text_size: *tokens::TEXT.end(),
            ..Look::default()
        };
        tokens::apply(&ctx, look, Palette::new(false, look.accent));
        for &locale in Locale::ALL {
            let mut state = Settings {
                locale: Language::Fixed(locale),
                look,
                ..Settings::default()
            };
            state
                .tiles
                .rename_space(0, &"我的工作区 · Zusätzlicher Arbeitsbereich ".repeat(5));
            for editing in [false, true] {
                let mut nav = PrefsNav::default();
                let mut edits = vec![];
                let mut manager = LayoutManager::default();
                if editing {
                    manager.renaming = state.tiles.space_keys().next();
                    manager.rename_draft = state.tiles.space_name(0).unwrap().into();
                }
                drop(ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(362., 860.))),
                        ..Default::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let area = ui.available_rect_before_wrap();
                            manager.show(ui, &state, &mut nav, &mut edits);
                            for r in nav.slot_rects() {
                                assert!(
                                    area.expand(0.5).contains_rect(r),
                                    "{locale:?}, editing={editing}: {r:?} beyond {area:?}"
                                );
                                assert!(
                                    ui.clip_rect()
                                        .contains_rect(r.expand(tokens::FOCUS_RING_BLEED))
                                );
                            }
                        });
                    },
                ));
            }
        }
    }
}
