use super::super::{
    AuthTarget, GUIDE_MAX_HEIGHT, GuideAction, PermissionGuideState, nav::GuideNav,
    protected_label, short_path,
};
use crate::{
    i18n::Strings,
    preferences::permissions::{FolderDecision, PermissionSettings},
};
use egui::{Align, Layout, Ui, vec2};
use fs_macos::permissions::{self, ProtectedFolder};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};
use ui_kit::{
    components as c,
    theme::{Radius, Space, Tone, palette},
};

pub(in crate::app::permission_guide) fn scoped_tab_body(
    ui: &mut Ui,
    s: &Strings,
    home: &Path,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) -> f32 {
    let p = palette(ui.ctx());
    let footer_h = 36.;
    let max_body_h = (ui.available_height() - footer_h - Space::SM).max(160.);
    let mut content_h = 0_f32;
    let vis = if guide.measured_body_height > GUIDE_MAX_HEIGHT - 110. {
        egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded
    } else {
        egui::scroll_area::ScrollBarVisibility::AlwaysHidden
    };

    let bleed = ui_kit::theme::FOCUS_RING_BLEED;
    let inner_w = (ui.available_width() - 2. * bleed).max(200.);
    guide.nav.end_section();
    egui::ScrollArea::vertical()
        .id_salt("perm-scoped-scroll")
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

                    protected_folders_section(ui, s, home, perms, guide, actions);
                    media_libraries_row(ui, s, perms, &mut guide.nav, actions);
                    if !guide.external_volumes.is_empty() {
                        external_volumes_section(ui, s, perms, guide, actions);
                    }
                    custom_folders_section(ui, s, home, perms, &mut guide.nav, actions);
                    content_h = (ui.min_rect().max.y - start_y).max(0.) + 2. * bleed;
                });
        });

    guide.nav.end_section();
    let active_count = perms.active_scoped_roots().len();
    let busy = guide.is_busy();
    let can_apply = active_count > 0 && !busy;
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(bleed as i8, 0))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                let summary = if busy {
                    s.perm_waiting_system.to_owned()
                } else if active_count == 0 {
                    s.perm_no_folders_selected.to_owned()
                } else {
                    s.perm_selected_count_tpl
                        .replace("{count}", &active_count.to_string())
                };
                if busy {
                    c::status_dot(ui, Tone::Info);
                }
                c::colored_label(ui, p.subtext, summary);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let apply = c::button(
                        ui,
                        s.perm_apply_scan,
                        c::ButtonSpec {
                            variant: c::Variant::Primary,
                            enabled: can_apply,
                            ..c::ButtonSpec::default()
                        },
                    );
                    if can_apply && guide.nav.click_res(ui, &apply, Radius::CONTROL) {
                        actions.push(GuideAction::ApplyScoped);
                    }
                });
            });
        });
    content_h + Space::MD + footer_h
}

fn apply_protected_select_all(
    existing: &[(ProtectedFolder, PathBuf)],
    select_all: bool,
    perms: &mut PermissionSettings,
    selected_for_batch: &mut BTreeSet<String>,
    actions: &mut Vec<GuideAction>,
) {
    let mut synced_any = false;
    for (folder, path) in existing {
        if perms.decision(*folder) == FolderDecision::Granted {
            if perms.is_folder_enabled(path) != select_all {
                perms.upsert_scoped_folder(path.clone(), select_all);
                synced_any = true;
            }
        } else if select_all {
            selected_for_batch.insert(folder.key().to_owned());
        } else {
            selected_for_batch.remove(folder.key());
        }
    }
    if synced_any {
        actions.push(GuideAction::SyncScope);
    }
}

fn protected_folders_section(
    ui: &mut Ui,
    s: &Strings,
    home: &Path,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) {
    let existing: Vec<(ProtectedFolder, PathBuf)> = ProtectedFolder::ALL
        .into_iter()
        .filter_map(|f| {
            let path = f.path(home);
            permissions::directory_exists_silent(&path).then_some((f, path))
        })
        .collect();
    if existing.is_empty() {
        return;
    }

    let selected_pending: Vec<AuthTarget> = existing
        .iter()
        .filter(|(f, _)| {
            perms.decision(*f) != FolderDecision::Granted
                && guide.selected_for_batch.contains(f.key())
        })
        .map(|(f, path)| AuthTarget::Protected(*f, path.clone()))
        .collect();
    let busy = guide.is_busy();

    ui.horizontal(|ui| {
        c::strong(ui, s.perm_protected_heading);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !selected_pending.is_empty() {
                let label = s
                    .perm_start_guided_tpl
                    .replace("{count}", &selected_pending.len().to_string());
                let start = c::button(
                    ui,
                    label,
                    c::ButtonSpec {
                        size: c::Size::Sm,
                        enabled: !busy,
                        ..c::ButtonSpec::variant(c::Variant::Primary)
                    },
                );
                if !busy && guide.nav.click_res(ui, &start, Radius::CONTROL) {
                    actions.push(GuideAction::QueueProbes(selected_pending));
                }
            }
        });
    });

    let checked_count = existing
        .iter()
        .filter(|(f, path)| {
            if perms.decision(*f) == FolderDecision::Granted {
                perms.is_folder_enabled(path)
            } else {
                guide.selected_for_batch.contains(f.key())
            }
        })
        .count();
    let all_state = if checked_count == 0 {
        c::CheckState::Unchecked
    } else if checked_count == existing.len() {
        c::CheckState::Checked
    } else {
        c::CheckState::Indeterminate
    };

    c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::XS;
        let select_all_triggered = ui
            .horizontal(|ui| guide.nav.tristate_slot(ui, all_state, s.select_all))
            .inner;
        if select_all_triggered {
            let select_all = all_state != c::CheckState::Checked;
            apply_protected_select_all(
                &existing,
                select_all,
                perms,
                &mut guide.selected_for_batch,
                actions,
            );
        }
        let (sep, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), egui::Sense::hover());
        ui.painter()
            .rect_filled(sep, 0., palette(ui.ctx()).surface0);
        for (folder, path) in &existing {
            let row = ProtectedRow {
                s,
                home,
                folder: *folder,
                path,
                probing: guide.is_probing_path(path),
                busy,
            };
            protected_folder_row(
                ui,
                &row,
                perms,
                &mut guide.selected_for_batch,
                &mut guide.nav,
                actions,
            );
        }
    });
}

struct ProtectedRow<'a> {
    s: &'a Strings,
    home: &'a Path,
    folder: ProtectedFolder,
    path: &'a Path,
    probing: bool,
    busy: bool,
}

fn protected_folder_row(
    ui: &mut Ui,
    row: &ProtectedRow<'_>,
    perms: &mut PermissionSettings,
    selected: &mut std::collections::BTreeSet<String>,
    nav: &mut GuideNav,
    actions: &mut Vec<GuideAction>,
) {
    let decision = perms.decision(row.folder);
    let label = protected_label(row.folder, row.s);
    let tip = short_path(row.path, row.home);
    ui.horizontal(|ui| {
        if decision == FolderDecision::Granted {
            let mut enabled = perms.is_folder_enabled(row.path);
            let res = nav.checkbox_slot(ui, &mut enabled, label);
            let kb = nav.is_last_slot_focused() && nav.checkbox_activated();
            c::tooltip(res.clone(), &tip);
            if res.changed() || kb {
                perms.upsert_scoped_folder(row.path.to_path_buf(), enabled);
                actions.push(GuideAction::SyncScope);
            }
        } else {
            let mut picked = selected.contains(row.folder.key());
            let res = nav.checkbox_slot(ui, &mut picked, label);
            let kb = nav.is_last_slot_focused() && nav.checkbox_activated();
            c::tooltip(res.clone(), &tip);
            if res.changed() || kb {
                if picked {
                    selected.insert(row.folder.key().to_owned());
                } else {
                    selected.remove(row.folder.key());
                }
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            protected_folder_trailing(ui, row, decision, nav, actions);
        });
    });
}

fn protected_folder_trailing(
    ui: &mut Ui,
    row: &ProtectedRow<'_>,
    decision: FolderDecision,
    nav: &mut GuideNav,
    actions: &mut Vec<GuideAction>,
) {
    let s = row.s;
    if row.probing {
        c::status_dot(ui, Tone::Info);
        c::badge(ui, s.authorizing, Tone::Info);
        return;
    }
    match decision {
        FolderDecision::Granted => {
            c::badge(ui, s.perm_folder_allowed, Tone::Success);
        }
        FolderDecision::Denied => {
            let recheck = c::icon_button(ui, c::Icon::Refresh, s.recheck_access, false);
            if !row.busy && nav.click_res(ui, &recheck, Radius::CONTROL) {
                actions.push(GuideAction::QueueProbes(vec![AuthTarget::Protected(
                    row.folder,
                    row.path.to_path_buf(),
                )]));
            }
            let settings = c::button(
                ui,
                s.settings,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &settings, Radius::CONTROL) {
                actions.push(GuideAction::OpenFilesSettings);
            }
            c::badge(ui, s.perm_folder_denied, Tone::Danger);
        }
        FolderDecision::Unasked | FolderDecision::Skipped => {
            let auth = c::button(
                ui,
                s.perm_authorize,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    enabled: !row.busy,
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if !row.busy && nav.click_res(ui, &auth, Radius::CONTROL) {
                actions.push(GuideAction::QueueProbes(vec![AuthTarget::Protected(
                    row.folder,
                    row.path.to_path_buf(),
                )]));
            }
            let badge_text = if decision == FolderDecision::Skipped {
                s.perm_skipped
            } else {
                s.perm_not_requested
            };
            c::badge(ui, badge_text, Tone::Neutral);
        }
    }
}

fn external_volumes_section(
    ui: &mut Ui,
    s: &Strings,
    perms: &mut PermissionSettings,
    guide: &mut PermissionGuideState,
    actions: &mut Vec<GuideAction>,
) {
    let busy = guide.is_busy();
    let volumes: Vec<(PathBuf, bool)> = guide
        .external_volumes
        .iter()
        .map(|p| (p.clone(), guide.is_probing_path(p)))
        .collect();
    c::strong(ui, s.perm_external_heading);
    c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = Space::XS;
        for (path, probing) in volumes {
            let name = path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            let added = perms.scoped_folders.iter().any(|e| e.path == path);
            ui.horizontal(|ui| {
                if added {
                    let mut enabled = perms.is_folder_enabled(&path);
                    let res = guide.nav.checkbox_slot(ui, &mut enabled, &name);
                    let kb = guide.nav.is_last_slot_focused() && guide.nav.checkbox_activated();
                    if res.changed() || kb {
                        perms.upsert_scoped_folder(path.clone(), enabled);
                        actions.push(GuideAction::SyncScope);
                    }
                } else {
                    c::glyph(ui, c::Icon::HardDrive, palette(ui.ctx()).subtext);
                    c::label(ui, &name);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if probing {
                        c::status_dot(ui, Tone::Info);
                        c::badge(ui, s.authorizing, Tone::Info);
                    } else if added {
                        let rm = c::icon_button(ui, c::Icon::Close, s.close, false);
                        if guide.nav.click_res(ui, &rm, Radius::CONTROL) {
                            perms.remove_scoped_folder(&path);
                            actions.push(GuideAction::SyncScope);
                        }
                        c::badge(ui, s.perm_folder_allowed, Tone::Success);
                    } else {
                        let auth = c::button(
                            ui,
                            s.perm_authorize,
                            c::ButtonSpec {
                                size: c::Size::Sm,
                                enabled: !busy,
                                ..c::ButtonSpec::variant(c::Variant::Secondary)
                            },
                        );
                        if !busy && guide.nav.click_res(ui, &auth, Radius::CONTROL) {
                            actions.push(GuideAction::QueueProbes(vec![AuthTarget::Selected(
                                path.clone(),
                            )]));
                        }
                    }
                });
            });
        }
    });
}

fn custom_folders_section(
    ui: &mut Ui,
    s: &Strings,
    home: &Path,
    perms: &mut PermissionSettings,
    nav: &mut GuideNav,
    actions: &mut Vec<GuideAction>,
) {
    let p = palette(ui.ctx());
    let standard_paths: Vec<PathBuf> = ProtectedFolder::ALL
        .into_iter()
        .map(|f| f.path(home))
        .collect();
    let custom: Vec<(PathBuf, bool)> = perms
        .scoped_folders
        .iter()
        .filter(|e| {
            !standard_paths.contains(&e.path) && e.path.parent() != Some(Path::new("/Volumes"))
        })
        .map(|e| (e.path.clone(), e.enabled))
        .collect();

    ui.horizontal(|ui| {
        c::strong(ui, s.perm_custom_heading);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let add = c::button(
                ui,
                s.perm_add_folder,
                c::ButtonSpec {
                    size: c::Size::Sm,
                    icon: Some(c::Icon::Folder),
                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                },
            );
            if nav.click_res(ui, &add, Radius::CONTROL) {
                actions.push(GuideAction::PickFolders);
            }
        });
    });

    let custom_flow_id = ui.make_persistent_id("perm-custom-flow-h");
    c::animated_reveal(ui, "perm-custom-list", !custom.is_empty(), |ui| {
        c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
            ui.set_width(ui.available_width());
            c::animated_flow_height(ui, custom_flow_id, true, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = Space::XS;
                for (path, enabled) in &custom {
                    let display = short_path(path, home);
                    ui.horizontal(|ui| {
                        let mut on = *enabled;
                        let res = nav.checkbox_slot(ui, &mut on, "");
                        let kb = nav.is_last_slot_focused() && nav.checkbox_activated();
                        if res.changed() || kb {
                            perms.upsert_scoped_folder(path.clone(), on);
                            actions.push(GuideAction::SyncScope);
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let rm = c::icon_button(ui, c::Icon::Close, s.close, false);
                            if nav.click_res(ui, &rm, Radius::CONTROL) {
                                perms.remove_scoped_folder(path);
                                actions.push(GuideAction::SyncScope);
                            }
                            c::tooltip(
                                c::truncate_label(ui, &display, p.text),
                                path.display().to_string(),
                            );
                        });
                    });
                }
            });
        });
    });
}

fn media_libraries_row(
    ui: &mut Ui,
    s: &Strings,
    perms: &mut PermissionSettings,
    nav: &mut GuideNav,
    actions: &mut Vec<GuideAction>,
) {
    let mut on = perms.include_media_libraries;
    if nav.switch_slot(ui, &mut on, s.perm_media_libs_label) {
        perms.include_media_libraries = on;
        actions.push(GuideAction::SyncScope);
    }
}
