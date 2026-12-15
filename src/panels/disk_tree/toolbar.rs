use super::super::{View, is_disk_mount};
use crate::{
    app::navigation::TreeFocus,
    browser::Op,
    commands::Panel,
    disk::{Metric, Request},
    engine::Catalog,
};
use egui::{Rect, Ui, vec2};
use ui_kit::{components as c, theme};

pub(super) fn toolbar(
    ui: &mut Ui,
    view: &View,
    catalog: &Catalog,
    disk: &Request,
    index: &fs_index::VolumeIndex,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    // Pin metric toggle on the left and volume picker on the right on one exact vertical axis
    // (`theme::BUTTON`); the bottom status bar already owns the interactive path breadcrumbs.
    let row_h = (theme::BUTTON)
        .max(ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, true).ceil() + 8.);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), row_h),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::Space::XS;
            let tb_slot = |slot: u8| {
                view.focus.active_panel == Some(Panel::Tree)
                    && view.focus.tree == TreeFocus::Toolbar(slot)
            };
            let back_res = c::icon_button_enabled(
                ui,
                c::Icon::ChevronLeft,
                strings.disk_back,
                view.model.history.can_back(),
            );
            let back_f = tb_slot(0);
            c::paint_focus_ring_if(ui, back_res.rect, theme::Radius::CONTROL, back_f);
            if back_res.clicked()
                || (back_f && view.focus.activate && view.model.history.can_back())
            {
                out.push(Op::DiskBack);
            }
            let fwd_res = c::icon_button_enabled(
                ui,
                c::Icon::ChevronRight,
                strings.disk_forward,
                view.model.history.can_forward(),
            );
            let fwd_f = tb_slot(1);
            c::paint_focus_ring_if(ui, fwd_res.rect, theme::Radius::CONTROL, fwd_f);
            if fwd_res.clicked()
                || (fwd_f && view.focus.activate && view.model.history.can_forward())
            {
                out.push(Op::DiskForward);
            }
            ui.add_space(theme::Space::XS);
            ui.spacing_mut().item_spacing.x = theme::Space::SM;
            let mut mode = disk.metric;
            let seg_start = ui.cursor().min;
            let seg_changed = c::segmented(
                ui,
                &mut mode,
                &[
                    (Metric::Logical, strings.logical),
                    (Metric::Allocated, strings.allocated),
                ],
            );
            let seg_rect = Rect::from_min_max(
                egui::pos2(seg_start.x, ui.min_rect().top()),
                egui::pos2(
                    ui.cursor().left() - ui.spacing().item_spacing.x,
                    ui.min_rect().bottom(),
                ),
            );
            let seg_f = tb_slot(2);
            c::paint_focus_ring_if(ui, seg_rect, theme::Radius::CONTROL, seg_f);
            if seg_changed {
                out.push(Op::Metric(mode));
            } else if seg_f && view.focus.activate {
                let toggled = if disk.metric == Metric::Allocated {
                    Metric::Logical
                } else {
                    Metric::Allocated
                };
                out.push(Op::Metric(toggled));
            }

            search_actions(ui, view, index, disk, out);
            let path = index.volume.mount.display().to_string();
            let volume_name = index
                .volume
                .mount
                .file_name()
                .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            toolbar_volume_picker(
                ui,
                view,
                catalog,
                VolumePickerSpec {
                    volume_name: &volume_name,
                    path: &path,
                    is_disk: is_disk_mount(&index.volume.mount),
                    vol_focused: tb_slot(3),
                },
                out,
            );
        },
    );
}

#[derive(Clone, Copy)]
struct VolumePickerSpec<'a> {
    volume_name: &'a str,
    path: &'a str,
    is_disk: bool,
    vol_focused: bool,
}

fn toolbar_volume_picker(
    ui: &mut Ui,
    view: &View,
    catalog: &Catalog,
    spec: VolumePickerSpec<'_>,
    out: &mut Vec<Op>,
) {
    let VolumePickerSpec {
        volume_name,
        path,
        is_disk,
        vol_focused,
    } = spec;
    let disk = view.model.disk.as_ref().expect("published request");
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let button = c::tooltip(
            c::button(
                ui,
                volume_name,
                c::ButtonSpec {
                    icon: Some(if is_disk {
                        c::Icon::HardDrive
                    } else {
                        c::Icon::Folder
                    }),
                    size: c::Size::Sm,
                    ..c::ButtonSpec::default()
                },
            ),
            path,
        );
        c::paint_focus_ring_if(ui, button.rect, theme::Radius::CONTROL, vol_focused);
        if vol_focused && view.focus.activate && catalog.volumes.len() > 1 {
            let ids: Vec<_> = catalog.volumes.keys().copied().collect();
            let pos = ids.iter().position(|&id| id == disk.volume).unwrap_or(0);
            out.push(Op::Choose(ids[(pos + 1) % ids.len()]));
        }
        let popup_id = egui::Popup::default_response_id(&button);
        let shown = egui::Popup::menu(&button).show(|ui| {
            ui.spacing_mut().item_spacing.y = theme::Space::XS;
            for (&id, volume) in &catalog.volumes {
                if c::pill(
                    ui,
                    volume.index().volume.mount.display().to_string(),
                    id == disk.volume,
                )
                .clicked()
                {
                    out.push(Op::Choose(id));
                    ui.close();
                }
            }
        });
        ui_kit::layers::animate_popup(ui.ctx(), popup_id, shown.as_ref());
    });
}

fn search_actions(
    ui: &mut Ui,
    view: &View<'_>,
    index: &fs_index::VolumeIndex,
    disk: &Request,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    if ui.available_width() > 188. {
        if c::icon_button(ui, c::Icon::Search, strings.search_inside, false).clicked() {
            let dir = crate::unified::Location::at(index, disk.root.id);
            out.push(
                crate::app::search::Action::Scope(crate::unified::Scope::Folder(
                    dir,
                    crate::unified::Depth::Recursive,
                ))
                .op(),
            );
        }
        if c::icon_button(ui, c::Icon::Export, strings.export_list, false).clicked() {
            out.push(
                crate::app::search::Action::Export(crate::app::search::ExportKind::Folder).op(),
            );
        }
    }
}
