use super::{Edit, nav::PrefsNav, spotlight::SettingTarget as ST};
use crate::{
    browser::bytes,
    i18n::Strings,
    updater::{
        AUTHOR, BUILD_DATE, CURRENT_VERSION, InstallStage, REPO_DISPLAY, REPO_URL, UpdateStatus, ui,
    },
};
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{Radius, Space, Tone, palette},
};

fn meta_row(ui: &mut Ui, label: &str, right: impl FnOnce(&mut Ui)) {
    let p = palette(ui.ctx());
    let row_h = (ui_kit::text::line_height(ui.ctx(), ui_kit::tokens::TextRole::Body, false).ceil()
        + 8.)
        .max(28.);
    ui.horizontal(|ui| {
        ui.set_min_height(row_h);
        c::colored_label(ui, p.subtext, label);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn release_card(
    ui: &mut Ui,
    s: &Strings,
    update: &UpdateStatus,
    info: &crate::updater::ReleaseInfo,
    card_w: f32,
    nav: &mut PrefsNav,
    edits: &mut Vec<Edit>,
) {
    let p = palette(ui.ctx());
    let updating = matches!(update, UpdateStatus::Updating { .. });
    let failed = matches!(update, UpdateStatus::Failed { .. });
    let can_install = info.files.is_some();

    ui.allocate_ui_with_layout(vec2(card_w, 0.), Layout::top_down(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.y = Space::SM;
        ui.horizontal(|ui| {
            c::status_indicator(
                ui,
                Tone::Info,
                &format!("{} · v{}", s.update_available, info.version),
            );
            if let Some(files) = &info.files
                && files.dmg.size > 0
            {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    c::caption(ui, bytes(files.dmg.size), true);
                });
            }
        });

        if let Some(url) = ui::notes_card(ui, s, info, None) {
            edits.push(Edit::OpenUrl(url));
        }
        if ui::progress_block(ui, s, update) {
            edits.push(Edit::RevealLog);
        }

        if !updating && !failed && !can_install {
            c::wrap_caption(ui, s.update_no_asset, p.subtext);
        }

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            if updating {
                let cancellable = matches!(
                    update,
                    UpdateStatus::Updating {
                        stage: InstallStage::Downloading,
                        ..
                    }
                );
                let cancel_btn = c::button(
                    ui,
                    s.cancel,
                    c::ButtonSpec {
                        variant: c::Variant::Secondary,
                        enabled: cancellable,
                        ..c::ButtonSpec::default()
                    },
                );
                if cancellable && nav.click_res(ui, &cancel_btn, Radius::CONTROL) {
                    edits.push(Edit::CancelUpdate);
                }
            } else {
                let label = if !can_install || failed {
                    s.update_retry
                } else {
                    s.update_install_now
                };
                let install_btn = c::button(
                    ui,
                    label,
                    c::ButtonSpec {
                        variant: c::Variant::Primary,
                        icon: Some(c::Icon::Refresh),
                        ..c::ButtonSpec::default()
                    },
                );
                if nav.click_res(ui, &install_btn, Radius::CONTROL) {
                    edits.push(if can_install {
                        Edit::InstallUpdate
                    } else {
                        Edit::CheckUpdates
                    });
                }
                let open_btn = c::button(
                    ui,
                    s.update_open_release,
                    c::ButtonSpec {
                        variant: c::Variant::Ghost,
                        icon: Some(c::Icon::ExternalLink),
                        ..c::ButtonSpec::default()
                    },
                );
                if nav.click_res(ui, &open_btn, Radius::CONTROL) {
                    edits.push(Edit::OpenUrl(info.html_url.clone()));
                }
            }
        });
    });
}

fn update_section(
    ui: &mut Ui,
    s: &Strings,
    update: &UpdateStatus,
    card_w: f32,
    nav: &mut PrefsNav,
    edits: &mut Vec<Edit>,
) {
    let p = palette(ui.ctx());
    let checking = matches!(update, UpdateStatus::Checking);

    if let Some(info) = update.release() {
        release_card(ui, s, update, info, card_w, nav, edits);
        return;
    }

    let check_btn = c::button(
        ui,
        if checking {
            s.checking_updates
        } else {
            s.check_updates
        },
        c::ButtonSpec {
            icon: Some(c::Icon::Refresh),
            enabled: !checking,
            ..c::ButtonSpec::default()
        },
    );
    if !checking && nav.click_res(ui, &check_btn, Radius::CONTROL) {
        edits.push(Edit::CheckUpdates);
    }

    ui.add_space(Space::SM);
    match update {
        UpdateStatus::UpToDate(v) => {
            c::status_indicator(
                ui,
                Tone::Success,
                &format!("{} · v{v}", s.update_up_to_date),
            );
        }
        UpdateStatus::NotPublished => {
            c::colored_label(ui, p.subtext, s.update_not_published);
        }
        UpdateStatus::Failed { kind, .. } => {
            if let crate::updater::UpdateFailureKind::Limited(until) = kind {
                let left = until.saturating_sub(chrono::Utc::now().timestamp());
                if left <= 0 {
                    return;
                }
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(left.unsigned_abs()));
            }
            let (clicked, _) = c::banner(
                ui,
                Tone::Warning,
                &kind.message(s),
                kind.has_log().then_some(s.view_log),
                false,
            );
            if clicked {
                edits.push(Edit::RevealLog);
            }
            ui.add_space(Space::XS);
            let releases = c::button(
                ui,
                s.update_manual_download,
                c::ButtonSpec {
                    variant: c::Variant::Secondary,
                    icon: Some(c::Icon::ExternalLink),
                    ..c::ButtonSpec::default()
                },
            );
            if nav.click_res(ui, &releases, Radius::CONTROL) {
                edits.push(Edit::OpenUrl(crate::updater::LATEST_PAGE.into()));
            }
        }
        UpdateStatus::Idle
        | UpdateStatus::Checking
        | UpdateStatus::Available(_)
        | UpdateStatus::Updating { .. } => {}
    }
}

pub(super) fn show(
    ui: &mut Ui,
    s: &Strings,
    update: &UpdateStatus,
    nav: &mut PrefsNav,
    edits: &mut Vec<Edit>,
) -> f32 {
    let version = format!("v{CURRENT_VERSION}");
    let icon_tex = crate::brand_texture(ui.ctx(), 76.);
    let card_w = ui.available_width().min(440.);
    let start_y = ui.cursor().min.y;
    let mut natural_height = 0_f32;

    ui.vertical_centered(|ui| {
        ui.add_space(Space::LG);
        if let Some(tex) = icon_tex.as_ref() {
            ui.add(egui::Image::from_texture((tex.id(), vec2(76., 76.))));
        }
        ui.add_space(Space::SM);
        c::heading(ui, crate::NAME);
        ui.add_space(Space::LG);

        // Minimalist 4-row metadata card centered inside the content pane.
        let card_resp =
            ui.allocate_ui_with_layout(vec2(card_w, 0.), Layout::top_down(Align::Min), |ui| {
                c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = Space::XS;
                    meta_row(ui, s.about_author, |ui| {
                        ui.add_space(10.);
                        c::strong(ui, AUTHOR);
                    });
                    meta_row(ui, s.about_version, |ui| {
                        ui.add_space(10.);
                        c::mono(ui, &version);
                    });
                    meta_row(ui, s.about_build_date, |ui| {
                        ui.add_space(10.);
                        c::mono(ui, BUILD_DATE);
                    });
                    meta_row(ui, s.about_repo, |ui| {
                        let repo_btn = c::tooltip(
                            c::button(
                                ui,
                                REPO_DISPLAY,
                                c::ButtonSpec {
                                    variant: c::Variant::Ghost,
                                    size: c::Size::Sm,
                                    icon: Some(c::Icon::ExternalLink),
                                    monospace: true,
                                    ..c::ButtonSpec::default()
                                },
                            ),
                            s.open_repo_tip,
                        );
                        if nav.click_res(ui, &repo_btn, Radius::CONTROL) {
                            edits.push(Edit::OpenUrl(REPO_URL.into()));
                        }
                    });
                });
            });
        nav.mark_spotlight(ui, ST::AboutInfo, card_resp.response.rect);

        ui.add_space(Space::LG);
        let before_update_y = ui.cursor().min.y;
        let ((), update_h) = c::animated_height_measured(ui, "about-update-section", |ui| {
            nav.spot_row(ui, ST::AboutUpdates, |ui, nav| {
                update_section(ui, s, update, card_w, nav, edits);
            });
        });
        ui.add_space(Space::LG);
        natural_height = (before_update_y - start_y) + update_h + Space::LG;
    });
    natural_height
}

#[cfg(test)]
mod tests {
    use super::show;
    use crate::{
        i18n::Locale,
        updater::{InstallStage, ReleaseInfo, UpdateStatus},
    };

    #[test]
    fn about_release_card_renders_all_locales_without_overflow() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
        );
        let info = ReleaseInfo {
            version: "0.1.2".into(),
            html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.1.2".into(),
            notes: crate::updater::parse_release_notes(
                "- In-app release notes and one-click updater",
            ),
            files: Some(crate::updater::InstallFiles::sample().into()),
        };
        let states = [
            UpdateStatus::Failed {
                kind: crate::updater::UpdateFailureKind::Limited(
                    chrono::Utc::now().timestamp() + 3600,
                ),
                available: None,
            },
            UpdateStatus::Failed {
                kind: crate::updater::UpdateFailureKind::Http(403),
                available: None,
            },
            UpdateStatus::Failed {
                kind: crate::updater::UpdateFailureKind::Invalid,
                available: None,
            },
            UpdateStatus::Available(info.clone()),
            UpdateStatus::Available(ReleaseInfo {
                files: None,
                notes: Vec::new(),
                ..info.clone()
            }),
            UpdateStatus::Updating {
                info: info.clone(),
                stage: InstallStage::Downloading,
                downloaded: 3_000_000,
                total: 10_048_576,
            },
            UpdateStatus::Failed {
                kind: crate::updater::UpdateFailureKind::Install,
                available: Some(info),
            },
        ];
        for locale in Locale::ALL {
            let s = locale.strings();
            for status in &states {
                let mut edits = Vec::new();
                let mut used_w = 0.0_f32;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(520., 560.),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let mut nav = super::super::nav::PrefsNav::default();
                            let r = ui.scope(|ui| show(ui, s, status, &mut nav, &mut edits));
                            used_w = r.response.rect.width();
                        });
                    },
                );
                assert_ne!(out.shapes.len(), 0);
                assert!(
                    used_w <= 520.0,
                    "about overflowed for {}: {used_w}",
                    locale.code()
                );
            }
        }
    }

    #[test]
    fn limited_check_exposes_a_separate_release_link_and_clears_after_reset() {
        use crate::{
            preferences::{Edit, nav::PrefsNav},
            updater::{LATEST_PAGE, UpdateFailureKind},
        };
        use egui::{Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(true, look.accent));
        let now = chrono::Utc::now().timestamp();
        let frame = |deadline, events| {
            let mut nav = PrefsNav::default();
            let mut edits = vec![];
            let status = UpdateStatus::Failed {
                kind: UpdateFailureKind::Limited(deadline),
                available: None,
            };
            let result = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400., 320.),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        super::update_section(
                            ui,
                            &crate::i18n::EN,
                            &status,
                            380.,
                            &mut nav,
                            &mut edits,
                        );
                    });
                },
            );
            assert_ne!(result.shapes.len(), 0);
            (nav.slot_rects(), edits)
        };
        let (slots, edits) = frame(now + 1800, vec![]);
        assert!(edits.is_empty());
        assert_eq!(slots.len(), 2);
        assert!(!slots[0].intersects(slots[1]));
        let pos = slots[1].center();
        let click = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let (_, edits) = frame(
            now + 1800,
            vec![Event::PointerMoved(pos), click(true), click(false)],
        );
        assert!(matches!(edits.as_slice(),[Edit::OpenUrl(url)] if url == LATEST_PAGE));
        assert_eq!(frame(now - 1, vec![]).0.len(), 1);
    }

    #[test]
    fn retry_checks_metadata_instead_of_installing_an_incomplete_release() {
        use crate::preferences::{Edit, nav::PrefsNav};
        use egui::{Event, Modifiers, PointerButton};
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(true, look.accent));
        let status = UpdateStatus::Available(ReleaseInfo {
            version: "8.0.0".into(),
            html_url: crate::updater::LATEST_PAGE.into(),
            notes: Vec::new(),
            files: None,
        });
        let frame = |events| {
            let mut nav = PrefsNav::default();
            let mut edits = Vec::new();
            drop(ctx.run(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        super::update_section(
                            ui,
                            &crate::i18n::EN,
                            &status,
                            420.,
                            &mut nav,
                            &mut edits,
                        );
                    });
                },
            ));
            (nav.slot_rects(), edits)
        };
        let (slots, edits) = frame(Vec::new());
        assert_eq!(slots.len(), 2);
        assert!(edits.is_empty());
        let pos = slots[0].center();
        let event = |pressed| Event::PointerButton {
            pos,
            pressed,
            button: PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        let (_, edits) = frame(vec![Event::PointerMoved(pos), event(true), event(false)]);
        assert!(matches!(edits.as_slice(), [Edit::CheckUpdates]));
    }

    #[test]
    fn about_height_glides_smoothly_and_reports_adaptive_window_target() {
        let ctx = egui::Context::default();
        let look = ui_kit::tokens::Look::default();
        ui_kit::tokens::apply(&ctx, look, ui_kit::tokens::Palette::new(true, look.accent));
        let zh = Locale::by_code("zh-CN").expect("zh-CN");
        let s = zh.strings();
        let info = ReleaseInfo {
            version: "0.1.2".into(),
            html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.1.2".into(),
            notes: crate::updater::parse_release_notes(
                "- 更新内容第一条，展示版本核心变化\n- 更新内容第二条，支持后台校验与自动重启\n- 更新内容第三条，平滑高度过渡动画\n- 更新内容第四条，加固跨平台集成测试",
            ),
            files: Some(crate::updater::InstallFiles::sample().into()),
        };

        let mut prefs = crate::preferences::Preferences::default();
        prefs.open_about();
        let mut settings = crate::preferences::Settings {
            locale: crate::i18n::Language::Fixed(zh),
            ..Default::default()
        };

        let mut step =
            |t: f64, status: &UpdateStatus, prefs: &mut crate::preferences::Preferences| {
                let mut rendered_h = 0.0_f32;
                let _ = ctx.run(
                    egui::RawInput {
                        time: Some(t),
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(760., 680.),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let pctx = crate::preferences::PrefsContext {
                                table: &[],
                                status: "",
                                update: status,
                                registered: true,
                                history_enabled: true,
                                launch_at_login: false,
                                home: std::path::Path::new("/Users/tester"),
                                active_exclusions: &[],
                            };
                            let _ = prefs.show(ui, &mut settings, &pctx);
                            let mut edits = Vec::new();
                            let mut nav = super::super::nav::PrefsNav::default();
                            let r = ui.scope(|ui| show(ui, s, status, &mut nav, &mut edits));
                            rendered_h = r.response.rect.height();
                        });
                    },
                );
                (rendered_h, prefs.desired_window_height(look))
            };

        let (idle_h, idle_win) = step(0.0, &UpdateStatus::Idle, &mut prefs);
        assert_eq!(idle_win, None, "idle About fits in default 540pt window");

        let avail = UpdateStatus::Available(info);
        let (mid_h, avail_win) = step(0.06, &avail, &mut prefs);
        let win_h = avail_win.expect("release notes should request expanded window height");
        assert!(
            (542.0..=680.0).contains(&win_h),
            "expected clamped adaptive window height in 542..=680, got {win_h}"
        );

        let mut settled_h = mid_h;
        for i in 4..=40 {
            settled_h = step(f64::from(i) * 0.02, &avail, &mut prefs).0;
        }
        assert!(
            mid_h > idle_h && mid_h < settled_h - 10.,
            "expected smooth intermediate glide: idle={idle_h}, mid={mid_h}, settled={settled_h}"
        );
    }
}
