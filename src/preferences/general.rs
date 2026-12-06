use super::{Edit, MiddleClickFileAction, SearchEnterMode, Settings};
use crate::i18n::{Language, Locale};
use egui::Ui;
use ui_kit::{
    components::{self as c, switch},
    theme,
};

pub fn show(ui: &mut Ui, state: &mut Settings, launch_at_login: bool, edits: &mut Vec<Edit>) {
    let s = state.locale.strings();

    c::small(ui, s.general_startup);
    let mut autostart = launch_at_login;
    c::key_value_row(ui, s.launch_at_login, |ui| {
        if c::tooltip(switch(ui, &mut autostart, ""), s.launch_at_login).changed() {
            edits.push(Edit::LaunchAtLogin(autostart));
        }
    });
    c::key_value_row(ui, s.show_in_dock, |ui| {
        c::tooltip(
            switch(ui, &mut state.general.show_in_dock, ""),
            s.show_in_dock,
        );
    });

    ui.separator();
    c::small(ui, s.general_language_updates);
    c::key_value_row(ui, s.language, |ui| {
        let _ = language_picker(ui, state);
    });
    c::key_value_row(ui, s.auto_check_updates, |ui| {
        c::tooltip(
            switch(ui, &mut state.general.auto_check_updates, ""),
            s.auto_check_updates,
        );
    });

    ui.separator();
    c::small(ui, s.general_navigation);
    c::key_value_row(ui, s.search_enter_action, |ui| {
        c::segmented(
            ui,
            &mut state.general.search_enter,
            &[
                (SearchEnterMode::FocusResults, s.search_enter_focus),
                (SearchEnterMode::OpenFirst, s.search_enter_open),
            ],
        );
    });
    c::key_value_row(ui, s.middle_click_file, |ui| {
        c::segmented(
            ui,
            &mut state.general.middle_click_file,
            &[
                (MiddleClickFileAction::QuickLook, s.quick_look),
                (MiddleClickFileAction::Reveal, s.reveal),
            ],
        );
    });
    c::key_value_row(ui, s.auto_select_first, |ui| {
        c::tooltip(
            switch(ui, &mut state.general.auto_select_first_result, ""),
            s.auto_select_first,
        );
    });
}

fn language_picker(ui: &mut Ui, state: &mut Settings) -> (egui::Response, Option<egui::Rect>) {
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
    let popup = egui::Popup::menu(&button).show(|ui| {
        let max_label_w = std::iter::once(system_label.as_str())
            .chain(Locale::ALL.iter().map(|lang| lang.native_name()))
            .map(|label| {
                ui_kit::text::measure_line(ui.ctx(), label, theme::TextRole::Body, false)
                    .width_pt
                    .ceil()
            })
            .fold(0.0_f32, f32::max);
        let menu_w = (max_label_w + 46.).clamp(156., 240.);
        ui.set_width(menu_w);
        ui.set_max_width(menu_w);
        ui.spacing_mut().item_spacing.y = 2.;
        if c::menu_item(
            ui,
            &system_label,
            c::MenuItemSpec {
                checked: Some(state.locale == Language::System),
                ..c::MenuItemSpec::default()
            },
        )
        .clicked()
        {
            state.locale = Language::System;
            ui.close();
        }
        c::menu_divider(ui);
        for &lang in Locale::ALL {
            if c::menu_item(
                ui,
                lang.native_name(),
                c::MenuItemSpec {
                    checked: Some(state.locale == Language::Fixed(lang)),
                    ..c::MenuItemSpec::default()
                },
            )
            .clicked()
            {
                state.locale = Language::Fixed(lang);
                ui.close();
            }
        }
    });
    (button, popup.map(|inner| inner.response.rect))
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
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520., 460.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let r = ui.scope(|ui| show(ui, &mut state, true, &mut edits));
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
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (btn, pop) = language_picker(ui, state);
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
