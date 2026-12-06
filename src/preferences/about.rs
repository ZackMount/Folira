use super::Edit;
use crate::{
    i18n::Strings,
    updater::{AUTHOR, BUILD_DATE, CURRENT_VERSION, REPO_DISPLAY, REPO_URL, UpdateStatus},
};
use egui::{Align, Layout, Ui, vec2};
use ui_kit::{
    components as c,
    theme::{Space, Tone, palette},
};

fn meta_row(ui: &mut Ui, label: &str, right: impl FnOnce(&mut Ui)) {
    let p = palette(ui.ctx());
    ui.horizontal(|ui| {
        ui.set_min_height(28.);
        c::colored_label(ui, p.subtext, label);
        ui.with_layout(Layout::right_to_left(Align::Center), right);
    });
}

fn update_section(ui: &mut Ui, s: &Strings, update: &UpdateStatus, edits: &mut Vec<Edit>) {
    let p = palette(ui.ctx());
    let checking = matches!(update, UpdateStatus::Checking);
    if let UpdateStatus::Available(info) = update {
        let open_label = format!("{} · v{}", s.update_open_release, info.version);
        if c::button(
            ui,
            open_label,
            c::ButtonSpec {
                variant: c::Variant::Primary,
                icon: Some(c::Icon::ExternalLink),
                ..c::ButtonSpec::default()
            },
        )
        .clicked()
        {
            edits.push(Edit::OpenUrl(info.html_url.clone()));
        }
        ui.add_space(Space::XS);
    }

    if c::button(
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
    )
    .clicked()
    {
        edits.push(Edit::CheckUpdates);
    }

    ui.add_space(Space::SM);
    match update {
        UpdateStatus::Idle | UpdateStatus::Checking => {}
        UpdateStatus::UpToDate(v) => {
            c::status_indicator(
                ui,
                Tone::Success,
                &format!("{} · v{v}", s.update_up_to_date),
            );
        }
        UpdateStatus::Available(info) => {
            c::status_indicator(
                ui,
                Tone::Info,
                &format!("{} · v{}", s.update_available, info.version),
            );
        }
        UpdateStatus::NotPublished => {
            c::colored_label(ui, p.subtext, s.update_not_published);
        }
        UpdateStatus::Failed(reason) => {
            c::status_indicator(
                ui,
                Tone::Warning,
                &format!("{} · {reason}", s.update_failed),
            );
        }
    }
}

pub fn show(ui: &mut Ui, s: &Strings, update: &UpdateStatus, edits: &mut Vec<Edit>) {
    let version = format!("v{CURRENT_VERSION}");
    let icon_tex = c::image_bytes_texture(ui.ctx(), "folira-brand", crate::APP_ICON_PNG, 76.);
    let card_w = ui.available_width().min(392.);

    ui.vertical_centered(|ui| {
        ui.add_space(Space::LG);
        if let Some(tex) = icon_tex.as_ref() {
            ui.add(egui::Image::from_texture((tex.id(), vec2(76., 76.))));
        }
        ui.add_space(Space::SM);
        c::heading(ui, crate::NAME);
        ui.add_space(Space::LG);

        // Minimalist 4-row metadata card centered inside the content pane.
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
                    if repo_btn.clicked() {
                        edits.push(Edit::OpenUrl(REPO_URL.into()));
                    }
                });
            });
        });

        ui.add_space(Space::LG);
        update_section(ui, s, update, edits);
    });
}
