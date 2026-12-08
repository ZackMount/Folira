use super::{CURRENT_VERSION, InstallStage, ReleaseInfo, UpdateStatus};
use crate::{browser::bytes, i18n::Strings};
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{Space, Tone, palette},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    Install,
    Cancel,
    OpenUrl(String),
    RevealLog,
    Dismiss,
}

fn stage_label(s: &Strings, stage: InstallStage, downloaded: u64, total: u64) -> String {
    match stage {
        InstallStage::Downloading if total > 0 => {
            format!(
                "{} · {} / {}",
                s.update_downloading,
                bytes(downloaded),
                bytes(total)
            )
        }
        InstallStage::Downloading => s.update_downloading.to_owned(),
        InstallStage::Verifying => s.update_verifying.to_owned(),
        InstallStage::Installing => s.update_installing.to_owned(),
    }
}

fn notes_list(ui: &mut Ui, info: &ReleaseInfo) -> Option<String> {
    ui.set_width(ui.available_width());
    c::markdown_blocks(ui, &info.notes)
}

/// Renders the formatted release notes card (`What's New`), returning any clicked `https://` link.
/// Pass `Some(max_height)` inside fixed modals to bound card height with a scroll area,
/// or `None` when already hosted inside an outer scroll container (e.g. Preferences → About).
pub fn notes_card(
    ui: &mut Ui,
    s: &Strings,
    info: &ReleaseInfo,
    max_height: Option<f32>,
) -> Option<String> {
    let p = palette(ui.ctx());
    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::SM;
        c::strong(ui, s.update_whats_new);
        if info.notes.is_empty() {
            c::wrap_caption(ui, s.update_no_notes, p.subtext);
            return None;
        }
        if let Some(limit) = max_height {
            egui::ScrollArea::vertical()
                .id_salt(("update-notes-scroll", &info.version))
                .max_height(limit)
                .auto_shrink([false, true])
                .show(ui, |ui| notes_list(ui, info))
                .inner
        } else {
            notes_list(ui, info)
        }
    })
    .inner
}

/// Renders live download/verify/install progress or failure banner inside the update flow.
/// Returns `true` when the user clicked the "View Log" action on a failure banner.
pub fn progress_block(ui: &mut Ui, s: &Strings, status: &UpdateStatus) -> bool {
    match status {
        UpdateStatus::Updating {
            stage,
            downloaded,
            total,
            ..
        } => {
            let fraction = match stage {
                InstallStage::Downloading if *total > 0 => {
                    Some((*downloaded as f32 / *total as f32).clamp(0., 1.))
                }
                _ => None,
            };
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = Space::XS;
                c::caption(ui, stage_label(s, *stage, *downloaded, *total), true);
                c::progress_bar(ui, ui.id().with("update-install-progress"), fraction, 6.);
            });
            false
        }
        UpdateStatus::Failed { kind, .. } => {
            let (clicked, _) = c::banner(
                ui,
                Tone::Warning,
                kind.message(s),
                kind.has_log().then_some(s.view_log),
                false,
            );
            clicked
        }
        _ => false,
    }
}

fn dialog_footer(
    ui: &mut Ui,
    s: &Strings,
    status: &UpdateStatus,
    info: &ReleaseInfo,
    can_install: bool,
) -> Option<UpdateAction> {
    let updating = matches!(status, UpdateStatus::Updating { .. });
    let failed = matches!(status, UpdateStatus::Failed { .. });
    let mut action = None;
    ui.horizontal(|ui| {
        if c::button(
            ui,
            s.update_open_release,
            c::ButtonSpec {
                variant: c::Variant::Ghost,
                icon: Some(c::Icon::ExternalLink),
                ..c::ButtonSpec::default()
            },
        )
        .clicked()
        {
            action = Some(UpdateAction::OpenUrl(info.html_url.clone()));
        }

        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            if updating {
                let cancellable = matches!(
                    status,
                    UpdateStatus::Updating {
                        stage: InstallStage::Downloading,
                        ..
                    }
                );
                if c::button(
                    ui,
                    s.cancel,
                    c::ButtonSpec {
                        variant: c::Variant::Secondary,
                        enabled: cancellable,
                        ..c::ButtonSpec::default()
                    },
                )
                .clicked()
                {
                    action = Some(UpdateAction::Cancel);
                }
            } else {
                let primary_label = if failed {
                    s.update_retry
                } else {
                    s.update_install_now
                };
                if c::button(
                    ui,
                    primary_label,
                    c::ButtonSpec {
                        variant: c::Variant::Primary,
                        icon: Some(c::Icon::Refresh),
                        enabled: can_install,
                        ..c::ButtonSpec::default()
                    },
                )
                .clicked()
                {
                    action = Some(UpdateAction::Install);
                }
                if c::secondary(ui, s.update_later).clicked() {
                    action = Some(UpdateAction::Dismiss);
                }
            }
        });
    });
    action
}

/// Renders the full Software Update overlay dialog (icon, version badge, release notes, progress, actions).
pub fn dialog_body(ui: &mut Ui, s: &Strings, status: &UpdateStatus) -> Option<UpdateAction> {
    let info = status.release()?;
    let p = palette(ui.ctx());
    let width = ui.available_width().min(452.);
    ui.set_width(width);
    ui.set_max_width(width);
    ui.spacing_mut().item_spacing.y = Space::MD;
    ui.add_space(Space::XS);

    let icon_tex = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 44.);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = Space::MD;
        if let Some(tex) = icon_tex.as_ref() {
            ui.add(egui::Image::from_texture((tex.id(), vec2(44., 44.))));
        }
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.;
            c::heading(ui, format!("{} v{}", crate::NAME, info.version));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = Space::XS;
                c::badge(
                    ui,
                    format!("v{CURRENT_VERSION} → v{}", info.version),
                    Tone::Info,
                );
                if let Some(dmg) = &info.dmg
                    && dmg.size > 0
                {
                    c::caption(ui, format!("· {}", bytes(dmg.size)), true);
                }
            });
        });
    });

    let note_link = notes_card(ui, s, info, Some(200.));
    let mut reveal_log = false;
    c::animated_height(ui, "modal-update-progress", |ui| {
        reveal_log = progress_block(ui, s, status);
    });

    let updating = matches!(status, UpdateStatus::Updating { .. });
    let failed = matches!(status, UpdateStatus::Failed { .. });
    let can_install = info.dmg.is_some() && info.checksums_url.is_some();
    if !updating && !failed {
        if can_install {
            c::wrap_caption(ui, s.update_fda_reauth_note, p.subtext);
        } else {
            c::wrap_caption(ui, s.update_no_asset, p.subtext);
        }
    }
    dialog_footer(ui, s, status, info, can_install)
        .or_else(|| reveal_log.then_some(UpdateAction::RevealLog))
        .or_else(|| note_link.map(UpdateAction::OpenUrl))
}

#[cfg(test)]
mod tests {
    use super::{InstallStage, ReleaseInfo, UpdateStatus, dialog_body};
    use crate::{i18n::Locale, updater::ReleaseAsset};

    fn sample_release() -> ReleaseInfo {
        ReleaseInfo {
            version: "0.1.2".into(),
            html_url: "https://github.com/ZackMount/Folira/releases/tag/v0.1.2".into(),
            notes: super::super::parse_release_notes(
                "- 应用内显示版本更新日志，支持一键下载校验并重启更新\n- 加固跨平台字体与实时事件测试，消除 CI 环境波动",
            ),
            dmg: Some(ReleaseAsset {
                name: "Folira-0.1.2-arm64.dmg".into(),
                download_url:
                    "https://github.com/ZackMount/Folira/releases/download/v0.1.2/Folira-0.1.2-arm64.dmg"
                        .into(),
                size: 10_048_576,
            }),
            checksums_url: Some(
                "https://github.com/ZackMount/Folira/releases/download/v0.1.2/SHA256SUMS.txt"
                    .into(),
            ),
        }
    }

    #[test]
    fn update_dialog_and_about_render_all_states_without_overflow() {
        let ctx = egui::Context::default();
        ui_kit::tokens::apply(
            &ctx,
            ui_kit::tokens::Look::default(),
            ui_kit::tokens::Palette::new(true, ui_kit::tokens::Accent::Aurora),
        );
        let info = sample_release();
        let statuses = [
            UpdateStatus::Available(info.clone()),
            UpdateStatus::Updating {
                info: info.clone(),
                stage: InstallStage::Downloading,
                downloaded: 4_500_000,
                total: 10_048_576,
            },
            UpdateStatus::Updating {
                info: info.clone(),
                stage: InstallStage::Verifying,
                downloaded: 10_048_576,
                total: 10_048_576,
            },
            UpdateStatus::Updating {
                info: info.clone(),
                stage: InstallStage::Installing,
                downloaded: 10_048_576,
                total: 10_048_576,
            },
            UpdateStatus::Failed {
                kind: super::super::UpdateFailureKind::Install,
                available: Some(info.clone()),
            },
        ];

        for locale in Locale::ALL {
            let s = locale.strings();
            for (idx, status) in statuses.iter().enumerate() {
                let mut dialog_width = 0.0_f32;
                let mut notes_width = 0.0_f32;
                let out = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(640., 560.),
                        )),
                        ..egui::RawInput::default()
                    },
                    |ctx| {
                        egui::CentralPanel::default().show(ctx, |ui| {
                            let r = ui.scope(|ui| {
                                let _ = dialog_body(ui, s, status);
                            });
                            dialog_width = r.response.rect.width();
                            let n = ui.scope(|ui| {
                                ui.set_max_width(452.);
                                super::notes_card(ui, s, &info, Some(200.));
                            });
                            notes_width = n.response.rect.width();
                        });
                    },
                );
                assert_ne!(out.shapes.len(), 0);
                assert!(
                    dialog_width <= 454.0,
                    "dialog width overflowed for {} state#{idx}: dialog={dialog_width}, notes={notes_width}",
                    locale.code()
                );
            }
        }
    }
}
