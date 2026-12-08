use super::spotlight::SettingTarget as ST;
use super::{Settings, nav, toggle};
use crate::i18n::Strings;
use egui::{Align, Layout, Ui};
use ui_kit::{
    components as c,
    theme::{
        ENTER_SCALE, FADE_BLUR_CURVE, FADE_BLUR_RADIUS, PAGE_TRAVEL, SLIDE_DISTANCE, SPEED,
        SPRING_BOUNCE, SPRING_STIFFNESS, Space, TOOLTIP_DELAY, TREEMAP_STAGGER, Tone, palette,
    },
    tokens::Radius,
};

fn section_header<R>(ui: &mut Ui, title: &str, trailing: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        c::strong(ui, title);
        ui.with_layout(Layout::right_to_left(Align::Center), trailing)
            .inner
    })
    .inner
}

fn card(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::XS;
        body(ui);
    });
}

fn slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    unit: c::Unit,
    nav: &mut nav::PrefsNav,
    target: ST,
) {
    nav.spot_row(ui, target, |ui, nav| {
        c::key_value_row(ui, label, |ui| {
            nav.slider_slot(ui, value, range, unit);
        });
    });
}

fn global_section(
    ui: &mut Ui,
    state: &mut Settings,
    s: &Strings,
    nav: &mut nav::PrefsNav,
) -> egui::Response {
    let modified = !state.look.is_motion_default();
    let reset = section_header(ui, s.motion_global, |ui| {
        c::button(
            ui,
            s.reset_appearance,
            c::ButtonSpec {
                icon: Some(c::Icon::Refresh),
                size: c::Size::Sm,
                enabled: modified,
                ..c::ButtonSpec::variant(c::Variant::Secondary)
            },
        )
    });
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.reduce,
            &mut state.look.reduce_motion,
            nav,
            ST::MotionReduce,
        );
        toggle(
            ui,
            s.loop_border,
            &mut state.look.loop_border,
            nav,
            ST::MotionLoopBorder,
        );
        slider(
            ui,
            s.speed,
            &mut state.look.motion_speed,
            SPEED,
            c::Unit::Speed,
            nav,
            ST::MotionSpeed,
        );
        slider(
            ui,
            s.motion_spring_stiffness,
            &mut state.look.motion.spring_stiffness,
            SPRING_STIFFNESS,
            c::Unit::Percent,
            nav,
            ST::MotionSpringStiffness,
        );
        slider(
            ui,
            s.motion_spring_bounce,
            &mut state.look.motion.spring_bounce,
            SPRING_BOUNCE,
            c::Unit::Percent,
            nav,
            ST::MotionSpringBounce,
        );
    });
    reset
}

fn fade_blur_section(ui: &mut Ui, state: &mut Settings, s: &Strings, nav: &mut nav::PrefsNav) {
    let p = palette(ui.ctx());
    let preview_key = egui::Id::new("prefs-motion-blur-preview");
    let mut preview_open = ui
        .ctx()
        .data(|d| d.get_temp::<bool>(preview_key))
        .unwrap_or(false);
    section_header(ui, s.motion_fade_blur_section, |ui| {
        let preview = c::button(
            ui,
            s.motion_preview,
            c::ButtonSpec {
                icon: Some(c::Icon::Play),
                size: c::Size::Sm,
                ..c::ButtonSpec::variant(if preview_open {
                    c::Variant::Primary
                } else {
                    c::Variant::Secondary
                })
            },
        );
        nav.mark_spotlight(ui, ST::MotionFadeBlurPreview, preview.rect);
        if nav.click_res(ui, &preview, Radius::CONTROL) {
            preview_open = !preview_open;
            ui.ctx()
                .data_mut(|d| d.insert_temp(preview_key, preview_open));
        }
    });
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.motion_fade_blur,
            &mut state.look.motion.blur.enabled,
            nav,
            ST::MotionFadeBlurEnabled,
        );
        let blur_on = state.look.motion.blur.enabled;
        c::animated_reveal(ui, "motion-fade-blur-params", blur_on, |ui| {
            ui.spacing_mut().item_spacing.y = Space::XS;
            slider(
                ui,
                s.motion_fade_blur_radius,
                &mut state.look.motion.blur.radius,
                FADE_BLUR_RADIUS,
                c::Unit::Points,
                nav,
                ST::MotionFadeBlurRadius,
            );
            slider(
                ui,
                s.motion_fade_blur_curve,
                &mut state.look.motion.blur.curve,
                FADE_BLUR_CURVE,
                c::Unit::Speed,
                nav,
                ST::MotionFadeBlurCurve,
            );
        });
        c::animated_reveal(ui, "motion-blur-preview-card", preview_open, |ui| {
            ui.add_space(Space::XS);
            c::surface(ui, c::SurfaceKind::Tinted(Tone::Accent), Space::SM, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    c::glyph(ui, c::Icon::Pulse, p.accent[0]);
                    c::strong(ui, s.motion_preview_title);
                });
                c::wrap_caption(ui, s.motion_preview_body, p.subtext);
            });
        });
    });
}

fn overlays_and_pages_sections(
    ui: &mut Ui,
    state: &mut Settings,
    s: &Strings,
    nav: &mut nav::PrefsNav,
) {
    c::strong(ui, s.motion_windows_overlays);
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.motion_window_transitions,
            &mut state.look.motion.overlays.windows,
            nav,
            ST::MotionWindows,
        );
        toggle(
            ui,
            s.motion_overlays,
            &mut state.look.motion.overlays.overlays,
            nav,
            ST::MotionOverlays,
        );
        let show_overlay_params =
            state.look.motion.overlays.windows || state.look.motion.overlays.overlays;
        c::animated_reveal(ui, "motion-overlay-params", show_overlay_params, |ui| {
            ui.spacing_mut().item_spacing.y = Space::XS;
            slider(
                ui,
                s.enter_scale,
                &mut state.look.enter_scale,
                ENTER_SCALE,
                c::Unit::Percent,
                nav,
                ST::MotionEnterScale,
            );
            slider(
                ui,
                s.motion_slide_distance,
                &mut state.look.motion.overlays.slide_distance,
                SLIDE_DISTANCE,
                c::Unit::Percent,
                nav,
                ST::MotionSlideDistance,
            );
            slider(
                ui,
                s.motion_tooltip_delay,
                &mut state.look.motion.overlays.tooltip_delay,
                TOOLTIP_DELAY,
                c::Unit::Seconds,
                nav,
                ST::MotionTooltipDelay,
            );
        });
    });

    ui.add_space(Space::MD);
    c::strong(ui, s.motion_pages_workspace);
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.motion_page_transitions,
            &mut state.look.motion.pages.page_transitions,
            nav,
            ST::MotionPageTransitions,
        );
        c::animated_reveal(
            ui,
            "motion-page-params",
            state.look.motion.pages.page_transitions,
            |ui| {
                slider(
                    ui,
                    s.motion_page_travel,
                    &mut state.look.motion.pages.page_travel,
                    PAGE_TRAVEL,
                    c::Unit::Percent,
                    nav,
                    ST::MotionPageTravel,
                );
            },
        );
        toggle(
            ui,
            s.motion_reveals,
            &mut state.look.motion.pages.reveals,
            nav,
            ST::MotionReveals,
        );
    });
}

fn interactions_and_treemap_sections(
    ui: &mut Ui,
    state: &mut Settings,
    s: &Strings,
    nav: &mut nav::PrefsNav,
) {
    c::strong(ui, s.motion_lists_interactions);
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.motion_selection_glide,
            &mut state.look.motion.lists.selection_glide,
            nav,
            ST::MotionSelectionGlide,
        );
        toggle(
            ui,
            s.motion_smooth_scroll,
            &mut state.look.motion.lists.smooth_scroll,
            nav,
            ST::MotionSmoothScroll,
        );
        toggle(
            ui,
            s.motion_hover_transitions,
            &mut state.look.motion.lists.hover_transitions,
            nav,
            ST::MotionHoverTransitions,
        );
    });

    ui.add_space(Space::MD);
    c::strong(ui, s.motion_treemap_section);
    ui.add_space(Space::XS);
    card(ui, |ui| {
        toggle(
            ui,
            s.motion_treemap_motion,
            &mut state.look.motion.treemap.enabled,
            nav,
            ST::MotionTreemapEnabled,
        );
        c::animated_reveal(
            ui,
            "motion-treemap-params",
            state.look.motion.treemap.enabled,
            |ui| {
                slider(
                    ui,
                    s.motion_treemap_stagger,
                    &mut state.look.motion.treemap.stagger,
                    TREEMAP_STAGGER,
                    c::Unit::Percent,
                    nav,
                    ST::MotionTreemapStagger,
                );
            },
        );
    });
}

pub(super) fn show(ui: &mut Ui, state: &mut Settings, s: &Strings, nav: &mut nav::PrefsNav) {
    let reset = global_section(ui, state, s, nav);
    ui.add_space(Space::MD);
    fade_blur_section(ui, state, s, nav);
    ui.add_space(Space::MD);
    overlays_and_pages_sections(ui, state, s, nav);
    ui.add_space(Space::MD);
    interactions_and_treemap_sections(ui, state, s, nav);
    // Register the Reset button's keyboard slot after all controls so toggling the first control
    // from default state never inserts slot 0 ahead of it and steals keyboard focus.
    if !state.look.is_motion_default() && nav.click_res(ui, &reset, Radius::CONTROL) {
        state.look.reset_motion();
    }
}

#[cfg(test)]
mod tests {
    use super::show;
    use crate::{
        i18n::Locale,
        preferences::{Settings, nav::PrefsNav},
    };
    use egui::{Pos2, RawInput, Rect, vec2};
    use ui_kit::theme::{Look, Palette, apply};

    #[test]
    fn motion_page_renders_all_locales_and_resets_defaults() {
        let mut settings = Settings::default();
        assert!(settings.look.is_motion_default());
        settings.look.motion.blur.radius = 18.0;
        settings.look.motion.spring_bounce = 0.85;
        settings.look.motion.treemap.enabled = false;
        assert!(!settings.look.is_motion_default());

        let ctx = egui::Context::default();
        apply(
            &ctx,
            settings.look,
            Palette::new(false, settings.look.accent),
        );
        let mut nav = PrefsNav::default();
        for &locale in Locale::ALL {
            let s = locale.strings();
            let _ = ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560., 720.))),
                    time: Some(1.0),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(520.);
                        show(ui, &mut settings, s, &mut nav);
                    });
                },
            );
        }
        settings.look.reset_motion();
        assert!(settings.look.is_motion_default());
        assert_eq!(settings.look, Look::default());
    }
}
