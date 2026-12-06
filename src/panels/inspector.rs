use super::View;
use crate::{
    app::navigation::{ControlSlots, panel_control_slots_key},
    browser::{Op, bytes, date, ext, fraction, grouped, name, path},
    commands::{Command, Panel},
};
use egui::{Align, Layout, ScrollArea, Ui};
use fs_index::EntryFlags as F;
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::{Space, Tone},
};

fn meta_row(ui: &mut Ui, label: &str, value: &str, tip: Option<String>, compact_value: bool) {
    let p = palette(ui.ctx());
    let w = ui.available_width();
    if w < 200. {
        c::colored_label(ui, p.subtext, label);
        let res = if compact_value {
            c::caption(ui, value, true)
        } else {
            c::truncate_mono(ui, value, p.text)
        };
        if let Some(tip_text) = tip {
            c::tooltip(res, tip_text);
        }
        return;
    }
    ui.horizontal(|ui| {
        ui.set_min_height(22.);
        c::colored_label(ui, p.subtext, label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let res = if compact_value {
                c::caption(ui, value, true)
            } else {
                c::mono(ui, value)
            };
            if let Some(tip_text) = tip {
                c::tooltip(res, tip_text);
            }
        });
    });
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;
    let p = palette(ui.ctx());

    let Some(key) = view.model.selected.primary else {
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                panel_control_slots_key(Panel::Inspector),
                ControlSlots::default(),
            );
        });
        c::empty_state(
            ui,
            c::Icon::Info,
            strings.inspector,
            strings.selection,
            None,
        );
        return;
    };
    let Some(catalog) = view.catalog.filter(|catalog| catalog.live(key)) else {
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                panel_control_slots_key(Panel::Inspector),
                ControlSlots::default(),
            );
        });
        c::badge(ui, strings.updating, theme::Tone::Neutral);
        return;
    };
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    let model = index.metadata(id);
    let totals = index.totals(id);
    let panel_w = (ui.available_width() - 10.).floor().max(1.);
    let mut slots = ControlSlots::default();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    // Lock ScrollArea inner width strictly to the tile width so long filenames
                    // can never stretch cards or buttons past the right edge.
                    ui.set_width(panel_w);
                    ui.set_max_width(panel_w);
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    c::wrap_heading(ui, name(index, id));
                    let full = path(index, id).display().to_string();
                    ui.horizontal(|ui| {
                        ui.set_max_width(panel_w);
                        let copy_btn = c::icon_button(ui, c::Icon::Copy, strings.copy_path, false);
                        if copy_btn.clicked()
                            || view.control_slot(
                                ui,
                                Panel::Inspector,
                                &mut slots,
                                copy_btn.rect,
                                theme::Radius::CONTROL,
                            )
                        {
                            out.push(Op::Run(Command::CopyPaths));
                        }
                        c::tooltip(c::truncate_label(ui, &full, p.subtext), &full);
                    });
                    ui.horizontal_wrapped(|ui| {
                        c::badge(
                            ui,
                            if index.is_dir(id) {
                                strings.folders.to_owned()
                            } else {
                                ext(index, index.ext(id), strings)
                            },
                            Tone::Info,
                        );
                        for (flag, label) in [
                            (F::IS_SYMLINK, strings.symlink),
                            (F::IS_DATALESS, strings.dataless),
                            (F::IS_HARDLINK_DUP, strings.duplicate),
                        ] {
                            if model.flags.contains(flag) {
                                c::badge(ui, label, Tone::Warning);
                            }
                        }
                    });
                    meta_card(ui, strings, index, id, model, totals, panel_w);
                    actions(view, ui, strings, panel_w, &mut slots, out);
                });
        });
    ui.ctx()
        .data_mut(|d| d.insert_temp(panel_control_slots_key(Panel::Inspector), slots));
}

fn meta_card(
    ui: &mut Ui,
    strings: &crate::i18n::Strings,
    index: &fs_index::VolumeIndex,
    id: fs_index::EntryId,
    model: fs_index::Metadata,
    totals: fs_index::Totals,
    panel_w: f32,
) {
    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
        let inner_w = (panel_w - Space::MD * 2.).max(1.);
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);
        ui.spacing_mut().item_spacing.y = Space::XS;
        for (label, n) in [
            (strings.logical, totals.logical),
            (strings.allocated, totals.allocated),
        ] {
            meta_row(ui, label, &bytes(n), Some(format!("{n} B")), false);
            c::share_bar(
                ui,
                fraction(n, totals.logical.max(totals.allocated)),
                7.,
                None,
            );
        }
        if index.is_dir(id) {
            for (label, n) in [
                (strings.files, totals.files),
                (strings.folders, totals.dirs),
            ] {
                meta_row(ui, label, &grouped(n as usize), None, false);
            }
        }
        for (label, time) in [
            (strings.created, model.created),
            (strings.modified, model.modified),
        ] {
            meta_row(ui, label, &date(time), None, true);
        }
    });
}

#[derive(Clone, Copy)]
struct ActionSpec<'a> {
    icon: c::Icon,
    label: &'a str,
    tip: Option<&'a str>,
    variant: c::Variant,
    cmd: Command,
}

fn render_action(
    view: &View<'_>,
    ui: &mut Ui,
    spec: ActionSpec<'_>,
    width: f32,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let mut res = c::action_button_fill(ui, spec.icon, spec.label, spec.variant, width);
    if let Some(tip_text) = spec.tip {
        res = c::tooltip(res, tip_text);
    }
    if res.clicked()
        || view.control_slot(
            ui,
            Panel::Inspector,
            slots,
            res.rect,
            theme::Radius::CONTROL,
        )
    {
        out.push(Op::Run(spec.cmd));
    }
}

fn actions(
    view: &View<'_>,
    ui: &mut Ui,
    strings: &crate::i18n::Strings,
    panel_w: f32,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let w = panel_w.max(1.);
    let gap = Space::SM;
    let half = ((w - gap) * 0.5).floor().max(1.);
    ui.spacing_mut().item_spacing.y = gap;
    let specs = [
        ActionSpec {
            icon: c::Icon::ExternalLink,
            label: strings.open,
            tip: None,
            variant: c::Variant::Primary,
            cmd: Command::OpenItem,
        },
        ActionSpec {
            icon: c::Icon::Search,
            label: strings.quick_look,
            tip: None,
            variant: c::Variant::Secondary,
            cmd: Command::QuickLook,
        },
        ActionSpec {
            icon: c::Icon::Folder,
            label: strings.reveal_short,
            tip: Some(strings.reveal),
            variant: c::Variant::Secondary,
            cmd: Command::Reveal,
        },
        ActionSpec {
            icon: c::Icon::Grid,
            label: strings.analyze_short,
            tip: Some(strings.analyze),
            variant: c::Variant::Secondary,
            cmd: Command::Analyze,
        },
    ];
    if w >= 200. {
        for &[left, right] in specs.as_chunks::<2>().0 {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                render_action(view, ui, left, half, slots, out);
                render_action(view, ui, right, half, slots, out);
            });
        }
    } else {
        for spec in specs {
            render_action(view, ui, spec, w, slots, out);
        }
    }
    render_action(
        view,
        ui,
        ActionSpec {
            icon: c::Icon::Trash,
            label: strings.trash,
            tip: None,
            variant: c::Variant::Danger,
            cmd: Command::Trash,
        },
        w,
        slots,
        out,
    );
}
