use super::View;
use crate::{
    browser::{Op, bytes, date, ext, fraction, grouped, name, path},
    commands::Command,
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
        c::badge(ui, strings.updating, theme::Tone::Neutral);
        return;
    };
    let index = catalog.volumes[&key.volume].index();
    let id = key.entry;
    let model = index.metadata(id);
    let totals = index.totals(id);
    let panel_w = ui.available_width().max(1.);
    ScrollArea::vertical()
        .auto_shrink([false, false])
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
                if c::icon_button(ui, c::Icon::Copy, strings.copy_path, false).clicked() {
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
            c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
                let inner_w = (panel_w - Space::MD * 2. - 2.).max(1.);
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
            actions(ui, strings, panel_w, out);
        });
}

fn actions(ui: &mut Ui, strings: &crate::i18n::Strings, panel_w: f32, out: &mut Vec<Op>) {
    let w = (panel_w - 2.).floor().max(1.);
    let gap = Space::SM;
    let half = ((w - gap) * 0.5).floor().max(1.);
    ui.spacing_mut().item_spacing.y = gap;
    if w >= 200. {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if c::action_button_fill(
                ui,
                c::Icon::ExternalLink,
                strings.open,
                c::Variant::Primary,
                half,
            )
            .clicked()
            {
                out.push(Op::Run(Command::OpenItem));
            }
            if c::action_button_fill(
                ui,
                c::Icon::Search,
                strings.quick_look,
                c::Variant::Secondary,
                half,
            )
            .clicked()
            {
                out.push(Op::Run(Command::QuickLook));
            }
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if c::tooltip(
                c::action_button_fill(
                    ui,
                    c::Icon::Folder,
                    strings.reveal_short,
                    c::Variant::Secondary,
                    half,
                ),
                strings.reveal,
            )
            .clicked()
            {
                out.push(Op::Run(Command::Reveal));
            }
            if c::tooltip(
                c::action_button_fill(
                    ui,
                    c::Icon::Grid,
                    strings.analyze_short,
                    c::Variant::Secondary,
                    half,
                ),
                strings.analyze,
            )
            .clicked()
            {
                out.push(Op::Run(Command::Analyze));
            }
        });
    } else {
        for (icon, label, tip, variant, cmd) in [
            (
                c::Icon::ExternalLink,
                strings.open,
                strings.open,
                c::Variant::Primary,
                Command::OpenItem,
            ),
            (
                c::Icon::Search,
                strings.quick_look,
                strings.quick_look,
                c::Variant::Secondary,
                Command::QuickLook,
            ),
            (
                c::Icon::Folder,
                strings.reveal_short,
                strings.reveal,
                c::Variant::Secondary,
                Command::Reveal,
            ),
            (
                c::Icon::Grid,
                strings.analyze_short,
                strings.analyze,
                c::Variant::Secondary,
                Command::Analyze,
            ),
        ] {
            if c::tooltip(c::action_button_fill(ui, icon, label, variant, w), tip).clicked() {
                out.push(Op::Run(cmd));
            }
        }
    }
    if c::action_button_fill(ui, c::Icon::Trash, strings.trash, c::Variant::Danger, w).clicked() {
        out.push(Op::Run(Command::Trash));
    }
}
