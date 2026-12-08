use super::spotlight::SettingTarget as ST;
use super::{Edit, Preferences, Settings, nav, toggle};
use crate::i18n::Strings;
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{self, BORDER, DIM, FileIconStyle, GAP, Look, MARGIN, ROUND, TEXT, ThemeMode},
    tokens::Radius,
};

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AppearanceTab {
    #[default]
    General,
    Colors,
}

pub(super) fn general_appearance_is_default(state: &Settings) -> bool {
    let def = Look::default();
    let l = state.look;
    l.mode == def.mode
        && l.file_icons == def.file_icons
        && l.system_font == def.system_font
        && state.split_path_bar
        && (l.text_size - def.text_size).abs() < 1e-4
        && (l.gap - def.gap).abs() < 1e-4
        && (l.margin - def.margin).abs() < 1e-4
        && (l.rounding - def.rounding).abs() < 1e-4
        && (l.border - def.border).abs() < 1e-4
        && (l.dim - def.dim).abs() < 1e-4
}

pub(super) fn reset_general_appearance(state: &mut Settings) {
    let def = Look::default();
    state.look.mode = def.mode;
    state.look.file_icons = def.file_icons;
    state.look.system_font = def.system_font;
    state.split_path_bar = true;
    state.look.text_size = def.text_size;
    state.look.gap = def.gap;
    state.look.margin = def.margin;
    state.look.rounding = def.rounding;
    state.look.border = def.border;
    state.look.dim = def.dim;
}

fn appearance(ui: &mut Ui, state: &mut Settings, s: &Strings, nav: &mut nav::PrefsNav) {
    c::small(ui, s.appearance_theme);
    let l = &mut state.look;
    nav.spot_row(ui, ST::AppearanceMode, |ui, nav| {
        c::key_value_row(ui, s.mode, |ui| {
            nav.segmented_slot(
                ui,
                &mut l.mode,
                &[
                    (ThemeMode::System, s.system),
                    (ThemeMode::Dark, s.dark),
                    (ThemeMode::Light, s.light),
                ],
            )
        });
    });
    nav.spot_row(ui, ST::AppearanceFileIcons, |ui, nav| {
        c::key_value_row(ui, s.file_icon_style, |ui| {
            nav.segmented_slot(
                ui,
                &mut l.file_icons,
                &[
                    (FileIconStyle::System, s.file_icons_system),
                    (FileIconStyle::Vector, s.file_icons_vector),
                ],
            )
        });
    });
    ui.separator();
    c::small(ui, s.layout_geometry);
    toggle(
        ui,
        s.fonts,
        &mut l.system_font,
        nav,
        ST::AppearanceSystemFont,
    );
    toggle(
        ui,
        s.split_path_bar,
        &mut state.split_path_bar,
        nav,
        ST::AppearanceSplitPathBar,
    );
    for (target, label, value, range) in [
        (ST::AppearanceTextSize, s.size, &mut l.text_size, TEXT),
        (ST::AppearanceGap, s.gap, &mut l.gap, GAP),
        (ST::AppearanceMargin, s.margin, &mut l.margin, MARGIN),
        (ST::AppearanceRounding, s.radius, &mut l.rounding, ROUND),
        (ST::AppearanceBorder, s.border, &mut l.border, BORDER),
    ] {
        nav.spot_row(ui, target, |ui, nav| {
            c::key_value_row(ui, label, |ui| {
                nav.slider_slot(ui, value, range, c::Unit::Points);
            });
        });
    }
    nav.spot_row(ui, ST::AppearanceDim, |ui, nav| {
        c::key_value_row(ui, s.dim, |ui| {
            nav.slider_slot(ui, &mut l.dim, DIM, c::Unit::Percent);
        });
    });
}

impl Preferences {
    pub(super) fn appearance_page(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        ui.horizontal(|ui| {
            self.nav.segmented_slot(
                ui,
                &mut self.appearance_tab,
                &[
                    (AppearanceTab::General, s.appearance_general),
                    (AppearanceTab::Colors, s.appearance_colors),
                ],
            );
            if self.appearance_tab == AppearanceTab::General {
                let modified = !general_appearance_is_default(state);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let reset = c::button(
                        ui,
                        s.reset_appearance,
                        c::ButtonSpec {
                            icon: Some(c::Icon::Refresh),
                            size: c::Size::Sm,
                            enabled: modified,
                            ..c::ButtonSpec::variant(c::Variant::Secondary)
                        },
                    );
                    self.nav.mark_spotlight(ui, ST::AppearanceReset, reset.rect);
                    if modified && self.nav.click_res(ui, &reset, Radius::CONTROL) {
                        reset_general_appearance(state);
                    }
                });
            }
        });
        ui.add_space(theme::Space::MD);
        let sub_origin = ui.cursor().min;
        let sub_stage = egui::Rect::from_min_size(
            sub_origin,
            egui::vec2(ui.available_width().max(160.), 10_000.),
        );
        c::animated_page_switch(
            ui,
            egui::Id::new("prefs-appearance-subtab"),
            self.appearance_tab as usize,
            c::PageAxis::Horizontal,
            sub_stage,
            |ui| {
                ui.set_width(sub_stage.width());
                ui.set_max_width(sub_stage.width());
                match self.appearance_tab {
                    AppearanceTab::General => appearance(ui, state, s, &mut self.nav),
                    AppearanceTab::Colors => {
                        self.colors.show(ui, state, &mut self.nav, edits);
                    }
                }
            },
        );
    }
}
