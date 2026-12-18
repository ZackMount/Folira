use super::ui::scoped;
use fs_macos::permissions::{self, ProtectedFolder};
use std::path::Path;

pub(super) const WIDTH: f32 = 528.;
pub(super) const MIN_HEIGHT: f32 = 220.;

use super::{
    GUIDE_MAX_HEIGHT, GuideAction, GuideContext, GuideReason, PermissionGuideState, PermissionTab,
    nav::{GuideNav, GuideNavCommand},
};
use crate::{commands::Command, i18n::Strings, preferences::permissions::PermissionSettings};
use egui::{Align, Id, Layout, Rect, Ui, pos2, vec2};
use ui_kit::{
    components::{self as c, PageAxis},
    theme::{Radius, Space, Tone, palette},
};

pub(super) fn body(
    ui: &mut Ui,
    gctx: &GuideContext<'_>,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
) -> (Vec<GuideAction>, f32) {
    let mut actions = Vec::new();
    let busy = guide.is_busy();
    if let Some(cmd) = guide
        .nav
        .begin_frame(ui.ctx(), &mut guide.tab, gctx.granted, busy)
    {
        match cmd {
            GuideNavCommand::Close | GuideNavCommand::Escape => actions.push(GuideAction::Close),
            GuideNavCommand::Probe => actions.push(GuideAction::Run(Command::Probe)),
        }
    }

    let l = ui_kit::theme::look(ui.ctx());
    let p = palette(ui.ctx());
    let card_rect = ui.available_rect_before_wrap();
    ui_kit::theme::shadow(ui.painter(), card_rect);
    ui.painter().rect(
        card_rect,
        l.rounding,
        p.base,
        (1_f32, p.surface0),
        egui::StrokeKind::Inside,
    );
    let inner_rect = card_rect.shrink(Space::LG);
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("permission-guide-card")
            .max_rect(inner_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(card_rect.shrink(1.));
    let w = inner_rect.width().max(240.);
    inner.set_width(w);
    inner.set_max_width(w);
    inner.spacing_mut().item_spacing.y = Space::MD;

    if gctx.granted {
        let top = inner.cursor().top();
        granted_view(&mut inner, gctx.s, &mut guide.nav, &mut actions);
        let natural_h = (inner.min_rect().max.y - top).max(0.);
        guide.nav.end_frame();
        return (actions, natural_h);
    }

    let top = inner.cursor().top();
    let mut tab = guide.tab;
    guide.nav.segmented_slot(
        &mut inner,
        &mut tab,
        &[
            (PermissionTab::FullDisk, gctx.s.perm_classic_full),
            (PermissionTab::Scoped, gctx.s.perm_classic_scoped),
        ],
        !busy,
    );
    if tab != guide.tab {
        guide.tab = tab;
        guide.nav.on_tab_changed(tab);
    }
    let header_h = (inner.cursor().top() - top).max(0.);

    let bleed = ui_kit::theme::FOCUS_RING_BLEED;
    let stage_rect = Rect::from_min_max(
        pos2(inner_rect.left() - bleed, inner.cursor().top()),
        pos2(inner_rect.right() + bleed, inner_rect.bottom()),
    );
    let page_index = match guide.tab {
        PermissionTab::FullDisk => 0,
        PermissionTab::Scoped => 1,
    };
    let page_natural_h = c::animated_page_switch(
        &mut inner,
        Id::new("permission-guide-stage"),
        page_index,
        PageAxis::Horizontal,
        stage_rect,
        |ui| {
            ui.set_width(stage_rect.width());
            ui.set_max_width(stage_rect.width());
            ui.spacing_mut().item_spacing.y = Space::MD;
            match guide.tab {
                PermissionTab::FullDisk => fda_tab_body(ui, gctx, guide, &mut actions),
                PermissionTab::Scoped => {
                    scoped::scoped_tab_body(ui, gctx.s, gctx.home, perms, guide, &mut actions)
                }
            }
        },
    );

    guide.nav.end_frame();
    (actions, header_h + page_natural_h)
}

fn granted_view(ui: &mut Ui, s: &Strings, nav: &mut GuideNav, actions: &mut Vec<GuideAction>) {
    let p = palette(ui.ctx());
    c::surface(ui, c::SurfaceKind::Tinted(Tone::Success), Space::LG, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::SM;
        let row_h = ui_kit::text::line_height(ui.ctx(), ui_kit::tokens::TextRole::Body, true)
            .ceil()
            .max(20.);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), row_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                c::glyph(ui, c::Icon::Check, p.tone(Tone::Success).fg);
                c::strong(ui, s.fda_granted_notice);
            },
        );
        c::wrap_label(ui, s.fda_granted_body, p.text);
    });
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let done = c::button(ui, s.done, c::ButtonSpec::variant(c::Variant::Primary));
            if nav.click_res(ui, &done, Radius::CONTROL) {
                actions.push(GuideAction::Close);
            }
            let recheck = c::secondary(ui, s.recheck_access);
            if nav.click_res(ui, &recheck, Radius::CONTROL) {
                actions.push(GuideAction::Run(Command::Probe));
            }
        });
    });
}

fn fda_reason_callout(ui: &mut Ui, reason: GuideReason, s: &Strings) {
    match reason {
        GuideReason::UpdatedReauth => {
            c::status_callout(
                ui,
                Tone::Warning,
                c::Icon::Refresh,
                s.perm_updated_title,
                s.perm_updated_body,
            );
        }
        GuideReason::FdaRevoked | GuideReason::AfterRestart => {
            c::status_callout(
                ui,
                Tone::Warning,
                c::Icon::AlertTriangle,
                s.perm_revoked_title,
                s.perm_revoked_body,
            );
        }
        GuideReason::Normal | GuideReason::FirstLaunch => {}
    }
}

fn fda_tab_body(
    ui: &mut Ui,
    gctx: &GuideContext<'_>,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) -> f32 {
    let s = gctx.s;
    let p = palette(ui.ctx());
    let icon_tex = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 48.)
        .or_else(|| {
            gctx.bundle
                .and_then(|path| c::file_icon_texture(ui.ctx(), path, 48.))
        });

    let footer_h = 34.;
    let max_body_h = (ui.available_height() - footer_h - Space::SM).max(160.);
    let mut content_h = 0_f32;
    let vis = if guide.measured_body_height > GUIDE_MAX_HEIGHT - 110. {
        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
    } else {
        egui::scroll_area::ScrollBarVisibility::AlwaysHidden
    };
    let bleed = ui_kit::theme::FOCUS_RING_BLEED;
    let inner_w = (ui.available_width() - 2. * bleed).max(200.);
    let reason = guide.reason;
    egui::ScrollArea::vertical()
        .id_salt("perm-fda-scroll")
        .max_height(max_body_h)
        .auto_shrink([false, true])
        .scroll_bar_visibility(vis)
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(bleed as i8))
                .show(ui, |ui| {
                    let start_y = ui.cursor().top();
                    ui.set_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.spacing_mut().item_spacing.y = Space::MD;
                    fda_reason_callout(ui, reason, s);
                    c::wrap_label(ui, s.fda_full_detail, p.text);
                    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = Space::SM;
                        ui.horizontal(|ui| {
                            c::badge(ui, s.fda_step1_title, Tone::Info);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let settings = c::button(
                                    ui,
                                    s.settings,
                                    c::ButtonSpec {
                                        size: c::Size::Sm,
                                        ..c::ButtonSpec::variant(c::Variant::Primary)
                                    },
                                );
                                if guide.nav.click_res(ui, &settings, Radius::CONTROL) {
                                    actions.push(GuideAction::Run(Command::Privacy));
                                }
                            });
                        });
                        c::wrap_label(ui, s.fda_step1_desc, p.text);
                    });
                    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = Space::SM;
                        c::badge(ui, s.fda_step2_title, Tone::Info);
                        c::wrap_label(ui, s.fda_step2_desc, p.text);
                        let app_name = gctx.bundle.and_then(Path::file_name).map_or_else(
                            || format!("{}.app", crate::NAME).into(),
                            |p| p.to_string_lossy(),
                        );
                        let drag =
                            c::drag_app_card(ui, icon_tex.as_ref(), &app_name, s.fda_drag_hint);
                        let kb_reveal = guide.nav.drag_card_slot(ui, &drag);
                        if drag.drag_started() {
                            actions.push(GuideAction::DragApp);
                        } else if drag.clicked() || kb_reveal {
                            actions.push(GuideAction::RevealApp);
                        }
                    });
                    c::strong(ui, s.fda_privacy_title);
                    c::wrap_caption(ui, s.fda_privacy_local, p.subtext);
                    c::wrap_caption(ui, s.fda_privacy_share, p.subtext);
                    content_h = (ui.min_rect().max.y - start_y).max(0.) + 2. * bleed;
                });
        });

    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(bleed as i8, 0))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let recheck = c::secondary(ui, s.recheck_access);
                    if guide.nav.click_res(ui, &recheck, Radius::CONTROL) {
                        actions.push(GuideAction::Run(Command::Probe));
                    }
                });
            });
        });
    content_h + Space::MD + footer_h
}

pub(super) fn height(
    guide: &PermissionGuideState,
    ctx: &egui::Context,
    granted: bool,
    home: &Path,
) -> f32 {
    let l = ui_kit::theme::look(ctx);
    let chrome = 2. * l.margin + l.bar_height() + l.gap + 2. * Space::LG + 4.;
    if guide.measured_body_height > 20. {
        return (chrome + guide.measured_body_height)
            .ceil()
            .clamp(MIN_HEIGHT, GUIDE_MAX_HEIGHT);
    }
    // First-frame estimate before initial measurement so the window opens near its final height.
    let estimate = if granted {
        228.
    } else if guide.tab == PermissionTab::FullDisk {
        if matches!(
            guide.reason,
            GuideReason::UpdatedReauth | GuideReason::FdaRevoked
        ) {
            508.
        } else {
            432.
        }
    } else {
        let folder_count = ProtectedFolder::ALL
            .into_iter()
            .filter(|f| permissions::directory_exists_silent(&f.path(home)))
            .count();
        let ext_rows = if guide.external_volumes.is_empty() {
            0.
        } else {
            40. + guide.external_volumes.len() as f32 * 34.
        };
        chrome + 190. + folder_count as f32 * 34. + ext_rows
    };
    estimate.ceil().clamp(MIN_HEIGHT, GUIDE_MAX_HEIGHT)
}
