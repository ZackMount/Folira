mod treemap;

use super::nav::PrefsNav;
use super::spotlight::SettingTarget as ST;
use super::{ColorAction, Edit, Settings};
use crate::i18n::Strings;
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{self, Palette, ThemeColorSlot, TreemapCategory, palette},
    tokens::{Radius, Space},
};

impl Settings {
    pub fn select_builtin_accent(&mut self, accent: theme::Accent) {
        self.active_color_preset = None;
        self.look.accent = accent;
        self.colors = theme::ColorScheme::default();
    }

    pub fn select_custom_color(&mut self, index: usize) {
        if let Some(preset) = self.custom_colors.get(index) {
            self.active_color_preset = Some(index);
            self.look.accent = preset.accent;
            self.colors = preset.colors.clone();
        }
    }

    pub fn next_custom_color_name(&self) -> String {
        let prefix = self.locale.strings().custom_color_prefix;
        let mut n = self.custom_colors.len() + 1;
        loop {
            let candidate = format!("{prefix} {n}");
            if self.custom_colors.iter().all(|p| p.name != candidate) {
                return candidate;
            }
            n += 1;
        }
    }

    /// Apply a color edit cleanly without mutating any built-in preset: if a built-in preset
    /// is currently active, automatically forks and activates a new custom color profile.
    pub fn edit_active_colors(&mut self, edit: impl FnOnce(&mut theme::ColorScheme)) {
        if let Some(idx) = self
            .active_color_preset
            .filter(|&i| i < self.custom_colors.len())
        {
            edit(&mut self.custom_colors[idx].colors);
            self.colors = self.custom_colors[idx].colors.clone();
            return;
        }
        let mut scheme = theme::ColorScheme::default();
        edit(&mut scheme);
        if !scheme.is_empty() {
            let preset = theme::SavedColorPreset {
                name: self.next_custom_color_name(),
                accent: self.look.accent,
                colors: scheme.clone(),
            };
            self.custom_colors.push(preset);
            self.active_color_preset = Some(self.custom_colors.len() - 1);
            self.colors = scheme;
        }
    }

    pub fn add_imported_color_preset(
        &mut self,
        name: Option<String>,
        accent: theme::Accent,
        colors: theme::ColorScheme,
    ) {
        let label = name
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| self.next_custom_color_name());
        self.custom_colors.push(theme::SavedColorPreset {
            name: label,
            accent,
            colors: colors.clone(),
        });
        self.active_color_preset = Some(self.custom_colors.len() - 1);
        self.look.accent = accent;
        self.colors = colors;
    }

    pub fn delete_active_custom_color(&mut self) {
        if let Some(idx) = self
            .active_color_preset
            .filter(|&i| i < self.custom_colors.len())
        {
            let base_accent = self.custom_colors.remove(idx).accent;
            self.select_builtin_accent(base_accent);
        }
    }

    pub(super) fn normalize_color_presets(&mut self) {
        if let Some(idx) = self.active_color_preset {
            if let Some(preset) = self.custom_colors.get(idx) {
                self.look.accent = preset.accent;
                self.colors = preset.colors.clone();
            } else {
                self.active_color_preset = None;
                self.colors = theme::ColorScheme::default();
            }
        } else {
            self.colors = theme::ColorScheme::default();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ActiveSlot {
    Theme(ThemeColorSlot),
    Treemap(TreemapCategory),
    CustomTreemap(usize),
}

#[derive(Default)]
pub struct ColorEditor {
    active: Option<ActiveSlot>,
}

impl ColorEditor {
    pub fn has_open_picker(&self) -> bool {
        self.active.is_some()
    }

    pub fn close_picker(&mut self) {
        self.active = None;
    }

    pub(super) fn open_slot(&mut self, slot: ActiveSlot) {
        self.active = Some(slot);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        let s = state.locale.strings();
        let dark = palette(ui.ctx()).dark;
        let resolved = Palette::from_scheme(dark, state.look.accent, &state.colors);

        nav.spot_row(ui, ST::ColorsToolbar, |ui, nav| {
            self.toolbar(ui, state, s, nav, edits);
        });
        ui.add_space(Space::MD);
        accent_presets_section(ui, state, dark, s, nav);
        if !state.custom_colors.is_empty() {
            ui.add_space(Space::SM);
            custom_presets_section(ui, state, dark, s, nav);
        }
        ui.add_space(Space::MD);
        self.theme_section(ui, state, dark, resolved, s, nav);
        ui.add_space(Space::MD);
        treemap::show(&mut self.active, ui, state, resolved, s, nav);
    }

    fn toolbar(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        s: &Strings,
        nav: &mut PrefsNav,
        edits: &mut Vec<Edit>,
    ) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
            let export = c::button(
                ui,
                s.export_colors,
                c::ButtonSpec {
                    icon: Some(c::Icon::Share),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &export, Radius::CONTROL) {
                edits.push(Edit::Color(ColorAction::Export));
            }
            let import = c::button(
                ui,
                s.import_colors,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &import, Radius::CONTROL) {
                edits.push(Edit::Color(ColorAction::Import));
            }
            if state.active_color_preset.is_some() {
                let del = c::button(
                    ui,
                    s.delete_color_preset,
                    c::ButtonSpec {
                        icon: Some(c::Icon::Trash),
                        size: c::Size::Sm,
                        ..c::ButtonSpec::variant(c::Variant::Danger)
                    },
                );
                if nav.click_res(ui, &del, Radius::CONTROL) {
                    self.active = None;
                    state.delete_active_custom_color();
                }
            }
        });
    }

    fn theme_section(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        dark: bool,
        resolved: Palette,
        s: &Strings,
        nav: &mut PrefsNav,
    ) {
        c::strong(ui, s.custom_theme_colors);
        ui.add_space(Space::XS);
        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = Space::XS;
            for slot in ThemeColorSlot::ALL {
                let target = ActiveSlot::Theme(slot);
                let is_open = self.active == Some(target);
                let current = resolved.theme_slot(slot);
                let is_custom = slot.get(state.colors.theme(dark)).is_some();
                let row_h =
                    (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, false).ceil() + 8.)
                        .max(28.);
                let row_resp = ui.horizontal(|ui| {
                    ui.set_min_height(row_h);
                    c::label(ui, theme_slot_label(slot, s));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = Space::XS;
                        if is_custom {
                            let reset =
                                c::icon_button(ui, c::Icon::Refresh, s.reset_single_color, false);
                            if nav.click_res(ui, &reset, Radius::CONTROL) {
                                state.edit_active_colors(|colors| {
                                    slot.set(colors.theme_mut(dark), None);
                                });
                            }
                        }
                        let sw = c::color_swatch_button(ui, ("theme-sw", slot), current, is_open);
                        if nav.click_res(ui, &sw, Radius::CONTROL) {
                            self.active = (!is_open).then_some(target);
                        }
                    });
                });
                nav.mark_spotlight(ui, ST::ColorsThemeSlot(slot), row_resp.response.rect);
                c::animated_reveal(ui, ("theme-drawer", slot), is_open, |ui| {
                    match c::color_picker_inline_with_nav(
                        ui,
                        ("theme-pick", slot),
                        current,
                        s.reset_single_color,
                        is_custom,
                        &mut |ui, res, is_text| {
                            if !is_open {
                                return false;
                            }
                            if is_text {
                                nav.text_slot(ui, res, Radius::CONTROL);
                                false
                            } else {
                                nav.click(ui, res.rect, Radius::CONTROL)
                            }
                        },
                    ) {
                        c::ColorEdit::Changed(hex) => {
                            state.edit_active_colors(|colors| {
                                slot.set(colors.theme_mut(dark), Some(hex));
                            });
                        }
                        c::ColorEdit::Reset => {
                            state.edit_active_colors(|colors| {
                                slot.set(colors.theme_mut(dark), None);
                            });
                        }
                        c::ColorEdit::None => {}
                    }
                });
            }
        });
    }
}

fn accent_presets_section(
    ui: &mut Ui,
    state: &mut Settings,
    dark: bool,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    c::strong(ui, s.accent);
    ui.add_space(Space::XS);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
        for (accent, label) in theme::Accent::ALL.into_iter().zip([
            s.monochrome,
            s.aurora,
            s.mauve,
            s.sunset,
            s.ocean,
            s.ember,
        ]) {
            let colors = Palette::new(dark, accent).accent;
            let selected = state.active_color_preset.is_none() && state.look.accent == accent;
            let pill = c::accent_pill(ui, label, colors, selected);
            nav.mark_spotlight(ui, ST::ColorsBuiltinAccent(accent), pill.rect);
            if nav.click_res(ui, &pill, pill.rect.height() * 0.5) {
                state.select_builtin_accent(accent);
            }
        }
    });
}

fn custom_presets_section(
    ui: &mut Ui,
    state: &mut Settings,
    dark: bool,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    c::small(ui, s.custom_color_presets);
    ui.add_space(Space::XS);
    let mut picked = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
        for (idx, preset) in state.custom_colors.iter().enumerate() {
            let colors = Palette::from_scheme(dark, preset.accent, &preset.colors).accent;
            let selected = state.active_color_preset == Some(idx);
            let pill = c::accent_pill(ui, &preset.name, colors, selected);
            nav.mark_spotlight(ui, ST::ColorsCustomPreset(idx), pill.rect);
            if nav.click_res(ui, &pill, pill.rect.height() * 0.5) {
                picked = Some(idx);
            }
        }
    });
    if let Some(idx) = picked {
        state.select_custom_color(idx);
    }
}

fn theme_slot_label(slot: ThemeColorSlot, s: &Strings) -> &'static str {
    match slot {
        ThemeColorSlot::AccentPrimary => s.color_accent_primary,
        ThemeColorSlot::AccentSecondary => s.color_accent_secondary,
        ThemeColorSlot::Highlight => s.color_search_highlight,
        ThemeColorSlot::WindowBg => s.color_window_bg,
        ThemeColorSlot::SurfaceBg => s.color_surface_bg,
        ThemeColorSlot::Text => s.color_text,
    }
}

#[cfg(test)]
mod tests {
    use super::Settings;
    use ui_kit::theme::{Accent, HexColor, Palette, ThemeColorSlot, TreemapCategory};

    #[test]
    fn editing_builtin_color_auto_forks_custom_preset_without_mutating_builtin() {
        let mut settings = Settings::default();
        assert_eq!(settings.look.accent, Accent::Monochrome);
        assert_eq!(settings.custom_colors.len(), 0);
        assert_eq!(settings.active_color_preset, None);
        assert_eq!(
            Palette::from_scheme(true, settings.look.accent, &settings.colors).base,
            egui::Color32::BLACK
        );

        // First edit while on built-in Monochrome spawns a new custom preset and activates it.
        settings.edit_active_colors(|c| {
            ThemeColorSlot::AccentPrimary.set(c.theme_mut(true), Some(HexColor(0xFF, 0x55, 0x22)));
        });
        assert_eq!(settings.custom_colors.len(), 1);
        assert_eq!(settings.active_color_preset, Some(0));
        assert_eq!(settings.custom_colors[0].accent, Accent::Monochrome);
        assert_eq!(
            settings.colors.dark.accent_primary,
            Some(HexColor(0xFF, 0x55, 0x22))
        );

        // Subsequent edits while the custom preset is active update it in place (no spam copies).
        settings.edit_active_colors(|c| {
            c.treemap
                .set(TreemapCategory::Video, Some(HexColor(0x11, 0x22, 0x33)));
        });
        assert_eq!(settings.custom_colors.len(), 1);
        assert_eq!(
            settings.custom_colors[0].colors.treemap.video,
            Some(HexColor(0x11, 0x22, 0x33))
        );

        // Switching back to built-in Monochrome keeps it 100% pristine.
        settings.select_builtin_accent(Accent::Monochrome);
        assert_eq!(settings.active_color_preset, None);
        assert!(settings.colors.is_empty());

        // Switching to Aurora and editing forks a second custom preset.
        settings.select_builtin_accent(Accent::Aurora);
        settings.edit_active_colors(|c| {
            ThemeColorSlot::Highlight.set(c.theme_mut(true), Some(HexColor(0xAA, 0xBB, 0xCC)));
        });
        assert_eq!(settings.custom_colors.len(), 2);
        assert_eq!(settings.active_color_preset, Some(1));
        assert_eq!(settings.custom_colors[1].accent, Accent::Aurora);
        assert_ne!(
            settings.custom_colors[0].name,
            settings.custom_colors[1].name
        );

        // Deleting the active custom preset removes it and returns cleanly to its base built-in.
        settings.delete_active_custom_color();
        assert_eq!(settings.custom_colors.len(), 1);
        assert_eq!(settings.active_color_preset, None);
        assert_eq!(settings.look.accent, Accent::Aurora);
        assert!(settings.colors.is_empty());

        // Original custom preset remains selectable with its edits intact.
        settings.select_custom_color(0);
        assert_eq!(settings.active_color_preset, Some(0));
        assert_eq!(settings.look.accent, Accent::Monochrome);
        assert_eq!(
            settings.colors.dark.accent_primary,
            Some(HexColor(0xFF, 0x55, 0x22))
        );
    }

    #[test]
    fn expandable_treemap_color_table_and_custom_categories_render_cleanly() {
        use crate::i18n::{Language, Locale};
        use ui_kit::theme::CustomTreemapCategory;

        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look {
            text_size: 18.0,
            ..ui_kit::tokens::Look::default()
        };
        ui_kit::tokens::apply(&ctx, look, Palette::new(false, look.accent));

        for &locale in Locale::ALL {
            let mut state = Settings {
                locale: Language::Fixed(locale),
                ..Default::default()
            };
            state.edit_active_colors(|c| {
                c.treemap.custom_categories.push(CustomTreemapCategory {
                    name: "3D Models".into(),
                    color: HexColor(0x06, 0xB6, 0xD4),
                    extensions: ".blend .fbx .usd".into(),
                });
            });
            let mut editor = super::ColorEditor {
                active: Some(super::ActiveSlot::Treemap(TreemapCategory::Video)),
            };
            let mut nav = super::PrefsNav::default();
            let mut edits = Vec::new();
            let mut used_w = 0.0_f32;
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(540., 900.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let r = ui.scope(|ui| editor.show(ui, &mut state, &mut nav, &mut edits));
                        used_w = r.response.rect.width();
                    });
                },
            );
            assert!(
                used_w <= 540.0,
                "treemap color editor overflowed for {} at 18pt: {used_w}",
                locale.code()
            );

            editor.active = Some(super::ActiveSlot::CustomTreemap(0));
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(540., 900.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let r = ui.scope(|ui| editor.show(ui, &mut state, &mut nav, &mut edits));
                        used_w = r.response.rect.width();
                    });
                },
            );
            assert!(
                used_w <= 540.0,
                "custom treemap category drawer overflowed for {} at 18pt: {used_w}",
                locale.code()
            );
        }
    }
}
