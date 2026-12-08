use super::ActiveSlot;
use crate::{
    i18n::Strings,
    preferences::{Settings, nav::PrefsNav, spotlight::SettingTarget as ST},
};
use egui::{Align, CursorIcon, Layout, Rect, Sense, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{
        self, CUSTOM_CATEGORY_DEFAULTS, CustomTreemapCategory, Palette, TreemapCategory, palette,
        parse_extensions, preview_extension_tokens,
    },
    tokens::{Radius, Space, Tone},
};

fn next_custom_category_name(existing: &[CustomTreemapCategory], prefix: &str) -> String {
    let mut n = existing.len() + 1;
    loop {
        let candidate = format!("{prefix} {n}");
        if existing.iter().all(|c| c.name != candidate) {
            return candidate;
        }
        n += 1;
    }
}

pub(super) fn show(
    active: &mut Option<ActiveSlot>,
    ui: &mut Ui,
    state: &mut Settings,
    resolved: Palette,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    ui.horizontal(|ui| {
        c::strong(ui, s.treemap_color_table);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let add_btn = c::button(
                ui,
                s.tm_add_category,
                c::ButtonSpec {
                    icon: Some(c::Icon::Plus),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &add_btn, Radius::CONTROL) {
                let mut new_idx = 0usize;
                let prefix = s.tm_custom_category_prefix;
                state.edit_active_colors(|colors| {
                    let color = CUSTOM_CATEGORY_DEFAULTS
                        [colors.treemap.custom_categories.len() % CUSTOM_CATEGORY_DEFAULTS.len()];
                    let name = next_custom_category_name(&colors.treemap.custom_categories, prefix);
                    colors
                        .treemap
                        .custom_categories
                        .push(CustomTreemapCategory {
                            name,
                            color,
                            extensions: String::new(),
                        });
                    new_idx = colors.treemap.custom_categories.len() - 1;
                });
                *active = Some(ActiveSlot::CustomTreemap(new_idx));
            }
        });
    });
    ui.add_space(Space::XS);

    let mut strip = Vec::with_capacity(12 + state.colors.treemap.custom_categories.len());
    strip.extend_from_slice(&resolved.treemap.as_array());
    strip.extend(
        state
            .colors
            .treemap
            .custom_categories
            .iter()
            .map(|c| c.color.to_color32()),
    );
    c::palette_strip(ui, &strip);
    ui.add_space(Space::SM);

    c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::XS;
        for cat in TreemapCategory::ALL {
            builtin_category_row(active, ui, state, resolved, cat, s, nav);
        }
        if !state.colors.treemap.custom_categories.is_empty() {
            ui.add_space(Space::XS);
            ui.separator();
            ui.add_space(Space::XS);
            custom_categories_list(active, ui, state, s, nav);
        }
    });
}

#[derive(Clone, Copy)]
struct CategoryRowSpec<'a> {
    title: &'a str,
    preview: &'a str,
    color: egui::Color32,
    is_open: bool,
    extra_right_w: f32,
}

fn category_header_row(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash + Copy,
    spec: CategoryRowSpec<'_>,
    trailing: impl FnOnce(&mut Ui, &mut PrefsNav),
    nav: &mut PrefsNav,
) -> bool {
    let p = palette(ui.ctx());
    let row_h =
        (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, false).ceil() + 8.).max(28.);
    let hex_w =
        (ui_kit::text::measure_line(ui.ctx(), "#FFFFFF", theme::TextRole::MonoSmall, false)
            .width_pt
            .ceil()
            + 32.)
            .max(96.);
    let right_reserve = hex_w + spec.extra_right_w + Space::SM;
    let mut toggled = false;

    ui.horizontal(|ui| {
        ui.set_min_height(row_h);
        let left_w = (ui.available_width() - right_reserve).max(64.);
        let (left_rect, left_res) = ui.allocate_exact_size(vec2(left_w, row_h), Sense::click());
        let left_res = left_res.on_hover_cursor(CursorIcon::PointingHand);
        if left_res.hovered() || spec.is_open {
            let tint = if spec.is_open { 0.55 } else { 0.35 };
            ui.painter()
                .rect_filled(left_rect, Radius::CONTROL, p.surface0.gamma_multiply(tint));
        }
        let chev = Rect::from_center_size(
            egui::pos2(left_rect.left() + 10., left_rect.center().y),
            egui::Vec2::splat(13.),
        );
        c::rotated_icon_at(
            ui,
            chev,
            ("tm-chev", id_salt),
            spec.is_open,
            c::Icon::ChevronRight,
            if spec.is_open { p.text } else { p.subtext },
            std::f32::consts::FRAC_PI_2,
        );
        let title_w =
            ui_kit::text::measure_line(ui.ctx(), spec.title, theme::TextRole::Body, false)
                .width_pt
                .ceil()
                .min((left_rect.width() - 26.).max(24.));
        let title_rect = Rect::from_min_max(
            egui::pos2(left_rect.left() + 22., left_rect.top()),
            egui::pos2(
                (left_rect.left() + 22. + title_w + 4.).min(left_rect.right() - 4.),
                left_rect.bottom(),
            ),
        );
        ui_kit::text::paint_truncated(
            &ui.painter_at(title_rect),
            title_rect,
            Align::Min,
            spec.title,
            theme::TextRole::Body,
            false,
            p.text,
        );
        let preview_left = title_rect.right() + 6.;
        if left_rect.right() - preview_left > 24. {
            let preview_rect = Rect::from_min_max(
                egui::pos2(preview_left, left_rect.top()),
                egui::pos2(left_rect.right() - 6., left_rect.bottom()),
            );
            ui_kit::text::paint_truncated(
                &ui.painter_at(preview_rect),
                preview_rect,
                Align::Min,
                spec.preview,
                theme::TextRole::MonoSmall,
                false,
                p.subtext,
            );
        }
        if nav.click_res(ui, &left_res, Radius::CONTROL) {
            toggled = true;
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            trailing(ui, nav);
            let sw = c::color_swatch_button(ui, ("tm-sw", id_salt), spec.color, spec.is_open);
            if nav.click_res(ui, &sw, Radius::CONTROL) {
                toggled = true;
            }
        });
    });

    toggled
}

fn builtin_category_drawer(
    ui: &mut Ui,
    state: &mut Settings,
    cat: TreemapCategory,
    current: egui::Color32,
    is_open: bool,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    let has_custom_color = state.colors.treemap.get(cat).is_some();
    let has_custom_exts = state.colors.treemap.has_custom_extensions(cat);
    c::animated_reveal(ui, ("tm-drawer", cat), is_open, |ui| {
        c::surface(ui, c::SurfaceKind::Card, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = Space::XS;
            let mut ext_draft = state.colors.treemap.effective_extensions_text(cat);
            let parsed_count = parse_extensions(&ext_draft).len();
            ui.horizontal(|ui| {
                c::small(ui, s.tm_extensions);
                c::badge(ui, parsed_count.to_string(), Tone::Neutral);
                if has_custom_exts {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let reset_ext =
                            c::icon_button(ui, c::Icon::Refresh, s.tm_reset_extensions, false);
                        if is_open && nav.click_res(ui, &reset_ext, Radius::CONTROL) {
                            state.edit_active_colors(|colors| {
                                colors.treemap.category_extensions.remove(&cat);
                            });
                        }
                    });
                }
            });
            let edit = c::text_area(
                ui,
                &mut ext_draft,
                c::TextAreaSpec {
                    min_rows: 3,
                    max_height: 92.,
                    ..c::TextAreaSpec::new(("tm-ext-edit", cat))
                },
            );
            if is_open {
                nav.text_slot(ui, &edit, Radius::CONTROL);
            }
            if edit.changed() {
                state.edit_active_colors(|colors| {
                    colors.treemap.category_extensions.insert(cat, ext_draft);
                });
            }

            ui.add_space(Space::XS);
            match c::color_picker_inline_with_nav(
                ui,
                ("tm-pick", cat),
                current,
                s.reset_single_color,
                has_custom_color,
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
                    state.edit_active_colors(|colors| colors.treemap.set(cat, Some(hex)));
                }
                c::ColorEdit::Reset => {
                    state.edit_active_colors(|colors| colors.treemap.set(cat, None));
                }
                c::ColorEdit::None => {}
            }
        });
    });
}

fn builtin_category_row(
    active: &mut Option<ActiveSlot>,
    ui: &mut Ui,
    state: &mut Settings,
    resolved: Palette,
    cat: TreemapCategory,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    let target = ActiveSlot::Treemap(cat);
    let is_open = *active == Some(target);
    let current = resolved.treemap.get(cat);
    let is_custom = state.colors.treemap.is_category_customized(cat);
    let preview = state.colors.treemap.preview_for(cat);
    let mut reset_all = false;
    let extra_w = if is_custom {
        theme::BUTTON + Space::XS
    } else {
        0.
    };

    let toggled = nav.spot_row(ui, ST::ColorsTreemapCategory(cat), |ui, nav| {
        category_header_row(
            ui,
            cat,
            CategoryRowSpec {
                title: treemap_cat_label(cat, s),
                preview: &preview,
                color: current,
                is_open,
                extra_right_w: extra_w,
            },
            |ui, nav| {
                if is_custom {
                    let reset = c::icon_button(ui, c::Icon::Refresh, s.reset_single_color, false);
                    if nav.click_res(ui, &reset, Radius::CONTROL) {
                        reset_all = true;
                    }
                }
            },
            nav,
        )
    });
    if reset_all {
        state.edit_active_colors(|colors| {
            colors.treemap.set(cat, None);
            colors.treemap.category_extensions.remove(&cat);
        });
    } else if toggled {
        *active = (!is_open).then_some(target);
    }

    builtin_category_drawer(ui, state, cat, current, is_open, s, nav);
}

fn custom_category_drawer(
    ui: &mut Ui,
    state: &mut Settings,
    idx: usize,
    current: egui::Color32,
    is_open: bool,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    let (mut name_draft, mut ext_draft) = {
        let cat = &state.colors.treemap.custom_categories[idx];
        (cat.name.clone(), cat.extensions.clone())
    };
    c::animated_reveal(ui, ("tm-custom-drawer", idx), is_open, |ui| {
        c::surface(ui, c::SurfaceKind::Card, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = Space::XS;
            c::key_value_row(ui, s.tm_category_name, |ui| {
                let name_edit = c::text_input(
                    ui,
                    &mut name_draft,
                    c::TextInputSpec {
                        width: 196.,
                        placeholder: s.tm_custom_category_prefix,
                        ..c::TextInputSpec::new(("tm-custom-name", idx))
                    },
                );
                if is_open {
                    nav.text_slot(ui, &name_edit, Radius::CONTROL);
                }
                if name_edit.changed() {
                    state.edit_active_colors(|colors| {
                        if let Some(slot) = colors.treemap.custom_categories.get_mut(idx) {
                            slot.name = name_draft;
                        }
                    });
                }
            });
            let parsed_count = parse_extensions(&ext_draft).len();
            ui.horizontal(|ui| {
                c::small(ui, s.tm_extensions);
                c::badge(ui, parsed_count.to_string(), Tone::Neutral);
            });
            let ext_edit = c::text_area(
                ui,
                &mut ext_draft,
                c::TextAreaSpec {
                    min_rows: 2,
                    max_height: 84.,
                    ..c::TextAreaSpec::new(("tm-custom-ext", idx))
                },
            );
            if is_open {
                nav.text_slot(ui, &ext_edit, Radius::CONTROL);
            }
            if ext_edit.changed() {
                state.edit_active_colors(|colors| {
                    if let Some(slot) = colors.treemap.custom_categories.get_mut(idx) {
                        slot.extensions = ext_draft;
                    }
                });
            }

            ui.add_space(Space::XS);
            if let c::ColorEdit::Changed(hex) = c::color_picker_inline_with_nav(
                ui,
                ("tm-custom-pick", idx),
                current,
                s.reset_single_color,
                false,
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
                state.edit_active_colors(|colors| {
                    if let Some(slot) = colors.treemap.custom_categories.get_mut(idx) {
                        slot.color = hex;
                    }
                });
            }
        });
    });
}

fn custom_categories_list(
    active: &mut Option<ActiveSlot>,
    ui: &mut Ui,
    state: &mut Settings,
    s: &Strings,
    nav: &mut PrefsNav,
) {
    let count = state.colors.treemap.custom_categories.len();
    let mut delete_idx = None;
    for idx in 0..count {
        let target = ActiveSlot::CustomTreemap(idx);
        let is_open = *active == Some(target);
        let (title, preview, current) = {
            let cat = &state.colors.treemap.custom_categories[idx];
            let display_name = if cat.name.trim().is_empty() {
                s.tm_custom_category_prefix.to_owned()
            } else {
                cat.name.clone()
            };
            let parsed = parse_extensions(&cat.extensions);
            (
                display_name,
                preview_extension_tokens(&parsed, "—"),
                cat.color.to_color32(),
            )
        };

        let toggled = nav.spot_row(ui, ST::ColorsCustomTreemapCategory(idx), |ui, nav| {
            category_header_row(
                ui,
                ("custom-cat", idx),
                CategoryRowSpec {
                    title: &title,
                    preview: &preview,
                    color: current,
                    is_open,
                    extra_right_w: theme::BUTTON + Space::XS,
                },
                |ui, nav| {
                    let del = c::icon_button_danger(ui, c::Icon::Trash, s.tm_delete_category);
                    if nav.click_res(ui, &del, Radius::CONTROL) {
                        delete_idx = Some(idx);
                    }
                },
                nav,
            )
        });
        if toggled {
            *active = (!is_open).then_some(target);
        }
        custom_category_drawer(ui, state, idx, current, is_open, s, nav);
    }

    if let Some(idx) = delete_idx {
        state.edit_active_colors(|colors| {
            if idx < colors.treemap.custom_categories.len() {
                colors.treemap.custom_categories.remove(idx);
            }
        });
        match *active {
            Some(ActiveSlot::CustomTreemap(open_idx)) if open_idx == idx => *active = None,
            Some(ActiveSlot::CustomTreemap(open_idx)) if open_idx > idx => {
                *active = Some(ActiveSlot::CustomTreemap(open_idx - 1));
            }
            _ => {}
        }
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
