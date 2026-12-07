use super::nav::PrefsNav;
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
        } else if !self.colors.is_empty() {
            // Migrate legacy pre-profile overrides into a named custom preset so built-in
            // presets remain strictly pristine.
            let name = self.next_custom_color_name();
            self.custom_colors.push(theme::SavedColorPreset {
                name,
                accent: self.look.accent,
                colors: self.colors.clone(),
            });
            self.active_color_preset = Some(self.custom_colors.len() - 1);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveSlot {
    Theme(ThemeColorSlot),
    Treemap(TreemapCategory),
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

        self.toolbar(ui, state, s, nav, edits);
        ui.add_space(Space::MD);
        accent_presets_section(ui, state, dark, s, nav);
        if !state.custom_colors.is_empty() {
            ui.add_space(Space::SM);
            custom_presets_section(ui, state, dark, s, nav);
        }
        ui.add_space(Space::MD);
        self.theme_section(ui, state, dark, resolved, s, nav);
        ui.add_space(Space::MD);
        self.treemap_section(ui, state, resolved, s, nav);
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
                ui.horizontal(|ui| {
                    ui.set_min_height(28.);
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
                if is_open {
                    match c::color_picker_inline_with_nav(
                        ui,
                        ("theme-pick", slot),
                        current,
                        s.reset_single_color,
                        is_custom,
                        &mut |ui, res, is_text| {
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
                }
            }
        });
    }

    fn treemap_section(
        &mut self,
        ui: &mut Ui,
        state: &mut Settings,
        resolved: Palette,
        s: &Strings,
        nav: &mut PrefsNav,
    ) {
        c::strong(ui, s.treemap_color_table);
        ui.add_space(Space::XS);
        c::palette_strip(ui, &resolved.treemap.as_array());
        ui.add_space(Space::SM);
        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = Space::XS;
            for cat in TreemapCategory::ALL {
                let target = ActiveSlot::Treemap(cat);
                let is_open = self.active == Some(target);
                let current = resolved.treemap.get(cat);
                let is_custom = state.colors.treemap.get(cat).is_some();
                ui.horizontal(|ui| {
                    ui.set_min_height(28.);
                    c::label(ui, treemap_cat_label(cat, s));
                    c::caption(ui, cat.sample_exts(), true);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = Space::XS;
                        if is_custom {
                            let reset =
                                c::icon_button(ui, c::Icon::Refresh, s.reset_single_color, false);
                            if nav.click_res(ui, &reset, Radius::CONTROL) {
                                state.edit_active_colors(|colors| colors.treemap.set(cat, None));
                            }
                        }
                        let sw = c::color_swatch_button(ui, ("tm-sw", cat), current, is_open);
                        if nav.click_res(ui, &sw, Radius::CONTROL) {
                            self.active = (!is_open).then_some(target);
                        }
                    });
                });
                if is_open {
                    match c::color_picker_inline_with_nav(
                        ui,
                        ("tm-pick", cat),
                        current,
                        s.reset_single_color,
                        is_custom,
                        &mut |ui, res, is_text| {
                            if is_text {
                                nav.text_slot(ui, res, Radius::CONTROL);
                                false
                            } else {
                                nav.click(ui, res.rect, Radius::CONTROL)
                            }
                        },
                    ) {
                        c::ColorEdit::Changed(hex) => {
                            state.edit_active_colors(|colors| colors.treemap.set(cat, Some(hex)));
                        }
                        c::ColorEdit::Reset => {
                            state.edit_active_colors(|colors| colors.treemap.set(cat, None));
                        }
                        c::ColorEdit::None => {}
                    }
                }
            }
        });
        let _ = theme::PAD;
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
            if nav.click_res(ui, &pill, theme::BUTTON / 2.) {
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
            if nav.click_res(ui, &pill, theme::BUTTON / 2.) {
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

fn treemap_cat_label(cat: TreemapCategory, s: &Strings) -> &'static str {
    match cat {
        TreemapCategory::Video => s.tm_cat_video,
        TreemapCategory::Audio => s.tm_cat_audio,
        TreemapCategory::Image => s.tm_cat_image,
        TreemapCategory::Archive => s.tm_cat_archive,
        TreemapCategory::Code => s.tm_cat_code,
        TreemapCategory::Document => s.tm_cat_document,
        TreemapCategory::DiskImage => s.tm_cat_disk_image,
        TreemapCategory::VirtualDisk => s.tm_cat_virtual_disk,
        TreemapCategory::AiModel => s.tm_cat_ai_model,
        TreemapCategory::AppBinary => s.tm_cat_app_binary,
        TreemapCategory::GamePack => s.tm_cat_game_pack,
        TreemapCategory::Other => s.tm_cat_other,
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
    fn loading_legacy_color_overrides_migrates_into_custom_preset() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut legacy = Settings::default();
        legacy.look.accent = Accent::Ocean;
        legacy.colors.dark.text = Some(HexColor(0xEE, 0xEE, 0xEE));
        legacy.save(&path).unwrap();

        let loaded = Settings::load(&path).unwrap();
        assert_eq!(loaded.custom_colors.len(), 1);
        assert_eq!(loaded.active_color_preset, Some(0));
        assert_eq!(loaded.custom_colors[0].accent, Accent::Ocean);
        assert_eq!(
            loaded.custom_colors[0].colors.dark.text,
            Some(HexColor(0xEE, 0xEE, 0xEE))
        );
    }
}
