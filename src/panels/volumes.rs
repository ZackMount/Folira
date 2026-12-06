use super::View;
use crate::{
    browser::{Op, bytes, fraction, grouped},
    commands::Command,
};
use egui::{ScrollArea, Ui};
use fs_macos::coordinator::State;
use std::sync::atomic::Ordering;
use ui_kit::{
    components as c,
    theme::{self, palette},
    tokens::{Space, Tone},
};

fn volume_card(
    view: &View<'_>,
    ui: &mut Ui,
    id: fs_index::VolumeId,
    card: &crate::browser::Card,
    card_w: f32,
    out: &mut Vec<Op>,
) {
    let s = view.strings;
    let p = palette(ui.ctx());
    let inner_w = (card_w - Space::MD * 2.).max(1.);
    ui.push_id(id, |ui| {
        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
            ui.set_width(inner_w);
            ui.set_max_width(inner_w);
            let mut enabled = view.model.filter.enabled.contains(&id);
            let path = card.mount.path.display().to_string();
            let name = card
                .mount
                .path
                .file_name()
                .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            let narrow = inner_w < 156.;
            let mut controls = |ui: &mut Ui| {
                if c::tooltip(c::switch(ui, &mut enabled, ""), &path).changed() {
                    out.push(Op::Enable(id, enabled));
                }
                if ui
                    .add_enabled_ui(card.progress.is_none(), |ui| {
                        c::icon_button(ui, c::Icon::Refresh, s.rescan, false)
                    })
                    .inner
                    .clicked()
                {
                    out.push(Op::Rescan(id));
                }
            };
            let row_h = theme::BUTTON;
            ui.allocate_ui_with_layout(
                egui::vec2(inner_w, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    c::glyph(ui, c::Icon::HardDrive, p.subtext);
                    // Reserve exact space for switch (34) + rescan icon button + two item gaps so
                    // the row never stretches the Inset card past the ScrollArea clip rect.
                    let controls_w = 34. + theme::BUTTON + ui.spacing().item_spacing.x * 2.;
                    let width = if narrow {
                        ui.available_width().max(24.)
                    } else {
                        (ui.available_width() - controls_w).max(24.)
                    };
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            c::tooltip(c::truncate_label(ui, &name, p.text), &path);
                        },
                    );
                    if !narrow {
                        controls(ui);
                    }
                },
            );
            if narrow {
                ui.horizontal(controls);
            }
            capacity(ui, id, &card.mount, s);
            if let Some(progress) = &card.progress {
                ui.horizontal(|ui| {
                    c::status_dot(ui, Tone::Info);
                    c::caption(
                        ui,
                        format!(
                            "{} · {} {}",
                            s.scanning,
                            grouped(progress.files_scanned.load(Ordering::Relaxed) as usize),
                            s.files
                        ),
                        true,
                    );
                });
            }
            if let Some(error) = &card.failure {
                c::wrap_label(ui, error, p.red);
            }
            if let Some(v) = view.catalog.and_then(|c| c.volumes.get(&id)) {
                status(ui, s, &v.coordinator);
            }
        });
    });
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let content_w = (ui.available_width() - 2.).floor().max(1.);
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_width(content_w);
            ui.set_max_width(content_w);
            let recovery = |path: &std::path::Path| {
                path == std::path::Path::new("/System/Volumes/Recovery")
                    || path == std::path::Path::new("/Volumes/Recovery")
            };
            let mut show = view.model.mounts == crate::browser::MountVisibility::All;
            if view
                .model
                .cards
                .values()
                .any(|card| recovery(&card.mount.path))
                && c::checkbox(ui, &mut show, s.auxiliary).changed()
            {
                out.push(Op::ShowRecovery(show));
            }
            for (&id, card) in &view.model.cards {
                if !show && recovery(&card.mount.path) && !view.model.filter.enabled.contains(&id) {
                    continue;
                }
                volume_card(view, ui, id, card, content_w, out);
            }
            presets(view, ui, out);
            ui.separator();
            if c::action_button_fill(
                ui,
                c::Icon::Shield,
                s.probe,
                c::Variant::Secondary,
                content_w,
            )
            .clicked()
            {
                out.push(Op::Run(Command::Probe));
            }
        });
}
fn presets(view: &View, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    c::strong(ui, s.presets);
    let presets = [
        (s.all, ""),
        (s.folders, "folder:"),
        (s.video, "ext:mov;mp4;mkv;avi;webm;m4v"),
        (s.audio, "ext:mp3;m4a;wav;flac;ogg;aac"),
        (s.images, "ext:png;jpg;jpeg;heic;gif;webp;tiff"),
        (s.archives, "ext:zip;7z;tar;gz;rar;xz;bz2"),
        (s.code, "ext:rs;py;js;ts;swift;cpp;c;h;go;java"),
        (s.apps, "(folder: .app) | ext:dmg;pkg"),
        (s.large, "file: size:>100mb"),
        (s.huge, "file: size:>1gb"),
        (
            s.hogs,
            "DerivedData | node_modules | /target/ | /Library/Caches/ | .dmg",
        ),
        (s.dataless, "dataless:"),
    ];
    for (title, group) in [(s.type_size, &presets[..8]), (s.cleanup, &presets[8..])] {
        c::small(ui, title);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::XS, Space::XS);
            for &(label, query) in group {
                if c::filter_chip(
                    ui,
                    label,
                    view.model.filter.text == query
                        && view.model.filter.options == fs_query::parser::Options::default(),
                )
                .clicked()
                {
                    out.push(Op::Preset(query));
                }
            }
        });
    }
}

fn status(ui: &mut Ui, s: &crate::i18n::Strings, c: &fs_macos::coordinator::IndexCoordinator) {
    let p = palette(ui.ctx());
    let (label, tone) = match c.state {
        State::Live => (
            format!("{} {}", grouped(c.index.count()), s.items),
            Tone::Neutral,
        ),
        State::CatchingUp => (
            format!("{} {} · {}", grouped(c.index.count()), s.items, s.catching),
            Tone::Warning,
        ),
        State::NeedsRescan => (
            format!("{} {} · {}", grouped(c.index.count()), s.items, s.stale),
            Tone::Warning,
        ),
    };
    c::badge(ui, label, tone);
    if let Some(path) = &c.last_denial {
        let badge = c::badge(
            ui,
            format!(
                "{} · {}",
                s.denied_events,
                grouped(c.denied_events as usize)
            ),
            Tone::Warning,
        );
        c::tooltip(badge, path.display().to_string());
    }
    if !c.scan_errors.is_empty() {
        let button = c::pill(
            ui,
            format!("{} · {}", s.partial, grouped(c.scan_errors.len())),
            false,
        );
        egui::Popup::menu(&button).show(|ui| {
            ui.set_width(360.);
            ScrollArea::vertical().max_height(150.).show_rows(
                ui,
                theme::ROW,
                c.scan_errors.len(),
                |ui, range| {
                    for i in range {
                        let (path, error) = &c.scan_errors[i];
                        let text = format!("{} · {error}", path.display());
                        c::tooltip(c::truncate_label(ui, &text, p.text), text);
                    }
                },
            );
        });
    }
}

fn capacity(
    ui: &mut Ui,
    id: fs_index::VolumeId,
    mount: &fs_macos::volumes::Mount,
    s: &crate::i18n::Strings,
) {
    c::progress_bar(
        ui,
        ui.id().with(("vol-cap", id)),
        Some(fraction(
            mount.total.saturating_sub(mount.available),
            mount.total,
        )),
        7.,
    );
    let free = bytes(mount.available);
    let total = bytes(mount.total);
    let full = format!("{free} {} / {total}", s.available);
    let compact = |text: &str| {
        let (number, unit) = text.split_once(' ').expect("formatted capacity");
        format!("{number}{}", &unit[..1])
    };
    let short = format!("{} {}/{}", compact(&free), s.available, compact(&total));
    c::single_line_value(ui, &full, &short);
}
