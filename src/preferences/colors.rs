use super::{ColorAction, Edit, Settings};
use crate::i18n::Strings;
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{self, Palette, ThemeColorSlot, TreemapCategory, palette},
    tokens::Space,
};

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
    pub fn show(&mut self, ui: &mut Ui, state: &mut Settings, edits: &mut Vec<Edit>) {
        let s = state.locale.strings();
        let dark = palette(ui.ctx()).dark;
        let resolved = Palette::from_scheme(dark, state.look.accent, &state.colors);

        self.toolbar(ui, state, s, edits);
        ui.add_space(Space::MD);
        accent_presets_section(ui, state, dark, s);
        ui.add_space(Space::MD);
        self.theme_section(ui, state, dark, resolved, s);
        ui.add_space(Space::MD);
        self.treemap_section(ui, state, resolved, s);
    }

    fn toolbar(&mut self, ui: &mut Ui, state: &Settings, s: &Strings, edits: &mut Vec<Edit>) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
            if c::button(
                ui,
                s.export_colors,
                c::ButtonSpec {
                    icon: Some(c::Icon::Share),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Color(ColorAction::Export));
            }
            if c::button(
                ui,
                s.import_colors,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            )
            .clicked()
            {
                edits.push(Edit::Color(ColorAction::Import));
            }
            if !state.colors.is_empty()
                && c::button(
                    ui,
                    s.reset_colors,
                    c::ButtonSpec {
                        icon: Some(c::Icon::Refresh),
                        size: c::Size::Sm,
                        ..c::ButtonSpec::variant(c::Variant::Danger)
                    },
                )
                .clicked()
            {
                self.active = None;
                edits.push(Edit::Color(ColorAction::Reset));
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
                        if is_custom
                            && c::icon_button(ui, c::Icon::Refresh, s.reset_single_color, false)
                                .clicked()
                        {
                            slot.set(state.colors.theme_mut(dark), None);
                        }
                        if c::color_swatch_button(ui, ("theme-sw", slot), current, is_open)
                            .clicked()
                        {
                            self.active = (!is_open).then_some(target);
                        }
                    });
                });
                if is_open {
                    match c::color_picker_inline(
                        ui,
                        ("theme-pick", slot),
                        current,
                        s.reset_single_color,
                        is_custom,
                    ) {
                        c::ColorEdit::Changed(hex) => {
                            slot.set(state.colors.theme_mut(dark), Some(hex));
                        }
                        c::ColorEdit::Reset => {
                            slot.set(state.colors.theme_mut(dark), None);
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
                        if is_custom
                            && c::icon_button(ui, c::Icon::Refresh, s.reset_single_color, false)
                                .clicked()
                        {
                            state.colors.treemap.set(cat, None);
                        }
                        if c::color_swatch_button(ui, ("tm-sw", cat), current, is_open).clicked() {
                            self.active = (!is_open).then_some(target);
                        }
                    });
                });
                if is_open {
                    match c::color_picker_inline(
                        ui,
                        ("tm-pick", cat),
                        current,
                        s.reset_single_color,
                        is_custom,
                    ) {
                        c::ColorEdit::Changed(hex) => {
                            state.colors.treemap.set(cat, Some(hex));
                        }
                        c::ColorEdit::Reset => {
                            state.colors.treemap.set(cat, None);
                        }
                        c::ColorEdit::None => {}
                    }
                }
            }
        });
        let _ = theme::PAD;
    }
}

fn accent_presets_section(ui: &mut Ui, state: &mut Settings, dark: bool, s: &Strings) {
    c::strong(ui, s.accent);
    ui.add_space(Space::XS);
    let custom_accent = state.colors.theme(dark).accent_primary.is_some()
        || state.colors.theme(dark).accent_secondary.is_some();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(Space::SM, Space::SM);
        for (accent, label) in theme::Accent::ALL
            .into_iter()
            .zip([s.aurora, s.mauve, s.sunset, s.ocean, s.ember])
        {
            let colors = Palette::new(dark, accent).accent;
            let selected = !custom_accent && state.look.accent == accent;
            if c::accent_pill(ui, label, colors, selected).clicked() {
                state.look.accent = accent;
                let overrides = state.colors.theme_mut(dark);
                overrides.accent_primary = None;
                overrides.accent_secondary = None;
            }
        }
    });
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
