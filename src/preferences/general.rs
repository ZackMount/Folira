use super::nav::PrefsNav;
use super::spotlight::SettingTarget as ST;
use super::{
    DragBehavior, DragModifier, DragTransferMode, Edit, MiddleClickFileAction, SearchEnterMode,
    Settings,
};
use crate::i18n::{Language, Locale};
use egui::{Key, Modifiers, Ui};
use ui_kit::{components as c, theme, tokens::Radius};

pub(super) fn show(
    ui: &mut Ui,
    state: &mut Settings,
    launch_at_login: bool,
    mut history_enabled: bool,
    nav: &mut PrefsNav,
    edits: &mut Vec<Edit>,
) {
    let s = state.locale.strings();

    c::small(ui, s.general_startup);
    let mut autostart = launch_at_login;
    nav.spot_row(ui, ST::GeneralLaunchAtLogin, |ui, nav| {
        c::setting_row(ui, s.launch_at_login, |ui| {
            if nav.switch_slot(ui, &mut autostart, s.launch_at_login) {
                edits.push(Edit::LaunchAtLogin(autostart));
            }
        });
    });
    nav.spot_row(ui, ST::GeneralShowInDock, |ui, nav| {
        c::setting_row(ui, s.show_in_dock, |ui| {
            let _ = nav.switch_slot(ui, &mut state.general.dock.show_in_dock, s.show_in_dock);
        });
    });
    let dock_visible = state.general.dock.show_in_dock;
    c::animated_reveal(ui, "general-hide-dock-row", dock_visible, |ui| {
        nav.spot_row(ui, ST::GeneralHideDockOnClose, |ui, nav| {
            c::setting_row(ui, s.hide_dock_on_close, |ui| {
                if dock_visible {
                    let _ = nav.switch_slot(
                        ui,
                        &mut state.general.dock.hide_dock_on_close,
                        s.hide_dock_on_close,
                    );
                } else {
                    let mut v = state.general.dock.hide_dock_on_close;
                    c::switch(ui, &mut v, "");
                }
            });
        });
    });

    ui.separator();
    c::small(ui, s.general_language_updates);
    nav.spot_row(ui, ST::GeneralLanguage, |ui, nav| {
        c::setting_row(ui, s.language, |ui| {
            let _ = language_picker(ui, state, nav);
        });
    });
    nav.spot_row(ui, ST::GeneralAutoCheckUpdates, |ui, nav| {
        c::setting_row(ui, s.auto_check_updates, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.auto_check_updates,
                s.auto_check_updates,
            );
        });
    });

    ui.separator();
    navigation_section(ui, state, nav);
    nav.spot_row(ui, ST::GeneralRecordHistory, |ui, nav| {
        c::setting_row(ui, s.record_searches, |ui| {
            if nav.switch_slot(ui, &mut history_enabled, s.record_searches) {
                edits.push(Edit::RememberSearches(history_enabled));
            }
        });
    });
}

fn navigation_section(ui: &mut Ui, state: &mut Settings, nav: &mut PrefsNav) {
    let s = state.locale.strings();
    c::small(ui, s.general_navigation);
    nav.spot_row(ui, ST::GeneralSearchEnter, |ui, nav| {
        c::setting_row(ui, s.search_enter_action, |ui| {
            nav.segmented_slot(
                ui,
                &mut state.general.search.search_enter,
                &[
                    (SearchEnterMode::FocusResults, s.search_enter_focus),
                    (SearchEnterMode::OpenFirst, s.search_enter_open),
                ],
            );
        });
    });
    nav.spot_row(ui, ST::GeneralMiddleClickFile, |ui, nav| {
        c::setting_row(ui, s.middle_click_file, |ui| {
            nav.segmented_slot(
                ui,
                &mut state.general.middle_click_file,
                &[
                    (MiddleClickFileAction::QuickLook, s.quick_look),
                    (MiddleClickFileAction::Reveal, s.reveal),
                ],
            );
        });
    });
    let key_symbol = state.general.drag_modifier.symbol();
    let marquee_lbl = s.drag_marquee_select.replace("{key}", key_symbol);
    let files_lbl = s.drag_files.replace("{key}", key_symbol);
    nav.spot_row(ui, ST::GeneralDragBehavior, |ui, nav| {
        c::setting_row(ui, s.drag_behavior, |ui| {
            nav.segmented_slot(
                ui,
                &mut state.general.drag_behavior,
                &[
                    (DragBehavior::MarqueeSelect, marquee_lbl.as_str()),
                    (DragBehavior::DragFiles, files_lbl.as_str()),
                ],
            );
        });
    });
    nav.spot_row(ui, ST::GeneralDragModifier, |ui, nav| {
        c::setting_row(ui, s.drag_modifier, |ui| {
            let options = DragModifier::ALL.map(|m| (m, m.symbol()));
            nav.segmented_slot(ui, &mut state.general.drag_modifier, &options);
        });
    });
    nav.spot_row(ui, ST::GeneralDragTransfer, |ui, nav| {
        c::setting_row(ui, s.drag_transfer, |ui| {
            nav.segmented_slot(
                ui,
                &mut state.general.drag_transfer,
                &[
                    (DragTransferMode::Copy, s.drag_transfer_copy),
                    (DragTransferMode::Move, s.drag_transfer_move),
                    (DragTransferMode::Reference, s.drag_transfer_reference),
                ],
            );
        });
    });
    search_and_events_rows(ui, state, nav);
}

fn search_and_events_rows(ui: &mut Ui, state: &mut Settings, nav: &mut PrefsNav) {
    let s = state.locale.strings();
    nav.spot_row(ui, ST::GeneralAutoSelectFirst, |ui, nav| {
        c::setting_row(ui, s.auto_select_first, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.search.auto_select_first_result,
                s.auto_select_first,
            );
        });
    });
    nav.spot_row(ui, ST::GeneralHideFoldersInSearch, |ui, nav| {
        c::setting_row(ui, s.hide_folders_in_search, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.search.hide_folders_in_search,
                s.hide_folders_in_search,
            );
        });
    });
    nav.spot_row(ui, ST::GeneralPinyinFuzzy, |ui, nav| {
        c::setting_row(ui, s.pinyin_fuzzy_search, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.search.matching.pinyin_fuzzy_search,
                s.pinyin_fuzzy_search,
            );
        });
    });
    nav.spot_row(ui, ST::GeneralTypoTolerance, |ui, nav| {
        c::setting_row(ui, s.typo_tolerance, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.search.matching.typo_tolerance,
                s.typo_tolerance,
            );
        });
    });
    nav.spot_row(ui, ST::GeneralShowCreatedColumn, |ui, nav| {
        c::setting_row(ui, s.col_show_created, |ui| {
            let _ = nav.switch_slot(
                ui,
                &mut state.general.search.columns.show_created_column,
                s.col_show_created,
            );
        });
    });
    nav.spot_row(ui, ST::GeneralEventLogMaxMb, |ui, nav| {
        c::setting_row(ui, s.event_log_max_mb, |ui| {
            let mut max_mb = state.general.event_log_max_mb;
            let (res, changed) = c::numeric_input_response(
                ui,
                "prefs-event-log-max-mb",
                &mut max_mb,
                super::model::EVENT_LOG_MIN_MB..=super::model::EVENT_LOG_MAX_MB,
                110.,
            );
            if changed {
                state.general.event_log_max_mb = max_mb;
            }
            nav.text_slot(ui, &res, Radius::CONTROL);
        });
    });
}

fn language_picker(
    ui: &mut Ui,
    state: &mut Settings,
    nav: &mut PrefsNav,
) -> (egui::Response, Option<egui::Rect>) {
    let s = state.locale.strings();
    let system_label = format!("{} ({})", s.system, Locale::system().native_name());
    let current_label = match state.locale {
        Language::System => system_label.clone(),
        Language::Fixed(loc) => loc.native_name().to_owned(),
    };
    let button = c::button(
        ui,
        &current_label,
        c::ButtonSpec {
            icon: Some(c::Icon::Globe),
            ..c::ButtonSpec::default()
        },
    );
    let popup_id = ui.make_persistent_id("prefs-language-popup");
    let cursor_key = popup_id.with("cursor");
    let current_idx = match state.locale {
        Language::System => 0,
        Language::Fixed(loc) => Locale::ALL
            .iter()
            .position(|&l| l == loc)
            .map_or(0, |i| i + 1),
    };
    if nav.click(ui, button.rect, Radius::CONTROL) {
        ui.ctx()
            .data_mut(|d| d.insert_temp(cursor_key, current_idx));
        egui::Popup::toggle_id(ui.ctx(), popup_id);
        ui.ctx().request_repaint();
    }
    let popup = egui::Popup::menu(&button)
        .id(popup_id)
        .align(egui::RectAlign::BOTTOM_END)
        .show(|ui| {
            language_popup_menu(ui, state, &system_label, cursor_key, current_idx);
        });
    (button, popup.map(|inner| inner.response.rect))
}

fn language_popup_menu(
    ui: &mut Ui,
    state: &mut Settings,
    system_label: &str,
    cursor_key: egui::Id,
    current_idx: usize,
) {
    let total = 1 + Locale::ALL.len();
    let mut cursor = ui
        .ctx()
        .data(|d| d.get_temp::<usize>(cursor_key))
        .unwrap_or(current_idx)
        .min(total - 1);
    let (up, down, confirm, esc) = ui.ctx().input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::ArrowUp),
            i.consume_key(Modifiers::NONE, Key::ArrowDown),
            i.consume_key(Modifiers::NONE, Key::Enter)
                || i.consume_key(Modifiers::NONE, Key::Space),
            i.consume_key(Modifiers::NONE, Key::Escape),
        )
    });
    if esc {
        ui.close();
        return;
    }
    if up || down {
        cursor = if up {
            (cursor + total - 1) % total
        } else {
            (cursor + 1) % total
        };
        c::set_keyboard_focus_visible(ui.ctx(), true);
        ui.ctx().request_repaint();
    }
    ui.ctx().data_mut(|d| d.insert_temp(cursor_key, cursor));

    let max_label_w = std::iter::once(system_label)
        .chain(Locale::ALL.iter().map(|lang| lang.native_name()))
        .map(|label| {
            ui_kit::text::measure_line(ui.ctx(), label, theme::TextRole::Body, false)
                .width_pt
                .ceil()
        })
        .fold(0.0_f32, f32::max);
    let menu_w = (max_label_w + 46.).clamp(156., 320.);
    ui.set_width(menu_w);
    ui.set_max_width(menu_w);
    ui.spacing_mut().item_spacing.y = 2.;
    let sys_res = c::menu_item(
        ui,
        system_label,
        c::MenuItemSpec {
            checked: Some(state.locale == Language::System),
            ..c::MenuItemSpec::default()
        },
    );
    c::paint_focus_ring_if(ui, sys_res.rect, Radius::CONTROL, cursor == 0);
    if sys_res.clicked() || (confirm && cursor == 0) {
        state.locale = Language::System;
        ui.close();
    }
    c::menu_divider(ui);
    for (i, &lang) in Locale::ALL.iter().enumerate() {
        let item_idx = i + 1;
        let res = c::menu_item(
            ui,
            lang.native_name(),
            c::MenuItemSpec {
                checked: Some(state.locale == Language::Fixed(lang)),
                ..c::MenuItemSpec::default()
            },
        );
        c::paint_focus_ring_if(ui, res.rect, Radius::CONTROL, cursor == item_idx);
        if res.clicked() || (confirm && cursor == item_idx) {
            state.locale = Language::Fixed(lang);
            ui.close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{language_picker, show};
    use crate::{
        i18n::{Language, Locale},
        preferences::Settings,
    };

    #[test]
    fn general_page_renders_all_locales_without_overflow() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
        );
        for &locale in Locale::ALL {
            let mut state = Settings {
                locale: Language::Fixed(locale),
                ..Default::default()
            };
            let mut edits = Vec::new();
            let mut used_w = 0.0_f32;
            ui_kit::text::begin_capture(&ctx);
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520., 460.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    let mut nav = super::super::nav::PrefsNav::default();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let r =
                            ui.scope(|ui| show(ui, &mut state, true, true, &mut nav, &mut edits));
                        used_w = r.response.rect.width();
                    });
                },
            );
            assert_ne!(out.shapes.len(), 0);
            assert!(
                used_w <= 520.0,
                "general page overflowed for {}: {used_w}",
                locale.code()
            );
            let texts = ui_kit::text::take_captured(&ctx).join(" ");
            assert!(
                texts.contains('⌃')
                    && texts.contains('⌥')
                    && texts.contains('⇧')
                    && texts.contains('⌘'),
                "expected native modifier symbols in {}: {texts}",
                locale.code()
            );
            assert!(
                !texts.contains("Ctrl"),
                "literal Ctrl leaked in {}: {texts}",
                locale.code()
            );
        }
    }

    #[test]
    fn language_popup_stays_compact_with_aligned_options() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(false, ui_kit::tokens::Accent::Aurora),
        );
        let mut state = Settings {
            locale: Language::Fixed(Locale::by_code("zh-CN").expect("zh-CN locale")),
            ..Default::default()
        };
        let mut button_rect = egui::Rect::NOTHING;
        let mut popup_rect = None;
        let run = |events: Vec<egui::Event>,
                   state: &mut Settings,
                   button_rect: &mut egui::Rect,
                   popup_rect: &mut Option<egui::Rect>| {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(560., 460.),
                    )),
                    events,
                    ..egui::RawInput::default()
                },
                |ctx| {
                    let mut nav = super::super::nav::PrefsNav::default();
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (btn, pop) = language_picker(ui, state, &mut nav);
                        *button_rect = btn.rect;
                        *popup_rect = pop;
                    });
                },
            );
        };
        run(vec![], &mut state, &mut button_rect, &mut popup_rect);
        let click = button_rect.center();
        run(
            vec![
                egui::Event::PointerMoved(click),
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut state,
            &mut button_rect,
            &mut popup_rect,
        );
        run(
            vec![
                egui::Event::PointerMoved(click),
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            &mut state,
            &mut button_rect,
            &mut popup_rect,
        );
        run(vec![], &mut state, &mut button_rect, &mut popup_rect);
        let rect = popup_rect.expect("opened language popup rect");
        assert!(
            rect.width() <= 260.,
            "language popup stretched too wide: {rect:?}"
        );
    }
}
