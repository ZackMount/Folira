use super::View;
use crate::app::search::{Action, filter_name};
use crate::{
    app::navigation::{ControlSlots, panel_control_slots_key},
    browser::{Op, bytes, fraction, grouped},
    commands::Panel,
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
    slots: &mut ControlSlots,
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
            let tip = mount_tooltip(&card.mount, &path, s);
            let name = card
                .mount
                .path
                .file_name()
                .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            let narrow = inner_w < 156.;
            let can_search=inner_w>202. && enabled && view.catalog.and_then(|c|c.index(id)).is_some();
            let mut controls = |ui: &mut Ui| {
                let sw = c::tooltip(c::switch(ui, &mut enabled, ""), &tip);
                let sw_act =
                    view.control_slot(ui, Panel::Volumes, slots, sw.rect, sw.rect.height() * 0.5);
                if sw.changed() {
                    out.push(Op::Enable(id, enabled));
                } else if sw_act {
                    out.push(Op::Enable(id, !enabled));
                }
                if can_search && let Some(v)=view.catalog.and_then(|c|c.index(id)){
                    let root=crate::unified::Root::capture(v);
                    let active=matches!(&view.model.filter.state.scope,crate::unified::Scope::Volumes(roots) if roots.contains(&root));
                    let finder=c::icon_button(ui,c::Icon::Search,s.search_inside,active);
                    if finder.clicked()||view.control_slot(ui,Panel::Volumes,slots,finder.rect,theme::Radius::CONTROL){
                        out.push(crate::app::search::Action::Scope(crate::unified::Scope::Volumes(vec![root])).op());
                    }
                }
                let rescan = ui
                    .add_enabled_ui(card.progress.is_none(), |ui| {
                        c::icon_button(ui, c::Icon::Refresh, s.rescan, false)
                    })
                    .inner;
                let rs_act = view.control_slot(
                    ui,
                    Panel::Volumes,
                    slots,
                    rescan.rect,
                    theme::Radius::CONTROL,
                );
                if rescan.clicked() || (rs_act && card.progress.is_none()) {
                    out.push(Op::Rescan(id));
                }
            };
            let row_h = (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, false).ceil()
                + 6.)
                .max(theme::BUTTON);
            ui.allocate_ui_with_layout(
                egui::vec2(inner_w, row_h),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    if theme::look(ui.ctx()).file_icons == theme::FileIconStyle::System {
                        let (icon_rect, _) = ui.allocate_exact_size(
                            egui::Vec2::splat(theme::ICON),
                            egui::Sense::hover(),
                        );
                        c::paint_entry_icon(ui.painter(), icon_rect, &card.mount.path, true, false);
                    } else {
                        let glyph = if super::is_disk_mount(&card.mount.path) {
                            c::Icon::HardDrive
                        } else {
                            c::Icon::Folder
                        };
                        c::glyph(ui, glyph, p.subtext);
                    }
                    // Reserve exact space for switch (34) + rescan icon button + two item gaps so
                    // the row never stretches the Inset card past the ScrollArea clip rect.
                    let controls_w = 34. + theme::BUTTON + ui.spacing().item_spacing.x * 2. + if can_search {theme::BUTTON+ui.spacing().item_spacing.x}else{0.};
                    let width = if narrow {
                        ui.available_width().max(24.)
                    } else {
                        (ui.available_width() - controls_w).max(24.)
                    };
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, row_h),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            c::tooltip(c::truncate_label(ui, &name, p.text), &tip);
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
            volume_card_footer(view, ui, id, card, &tip, slots, out);
        });
    });
}

fn volume_card_footer(
    view: &View<'_>,
    ui: &mut Ui,
    id: fs_index::VolumeId,
    card: &crate::browser::Card,
    tip: &str,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let s = view.strings;
    c::animated_reveal(ui, ("vol-scan", id), card.progress.is_some(), |ui| {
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
    });
    c::animated_reveal(ui, ("vol-err", id), card.failure.is_some(), |ui| {
        if let Some(error) = &card.failure {
            let callout = c::status_callout(
                ui,
                Tone::Danger,
                c::Icon::AlertTriangle,
                error.title(s),
                error.description(s),
            );
            c::tooltip(callout, format!("{tip}\n{}", error.detail));
        }
    });
    if let Some(v) = view.catalog.and_then(|c| c.volumes.get(&id)) {
        status(view, ui, id, s, &v.coordinator, slots, out);
    }
}

pub fn show(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let stage = ui.available_rect_before_wrap();
    let state_key = if view.access.is_paused() {
        1_u64
    } else if matches!(view.access, super::AccessState::ScopedActive(_)) {
        2_u64
    } else {
        3_u64
    };
    c::animated_content_fade(ui, ui.id().with("volumes-stage"), state_key, stage, |ui| {
        show_inner(view, ui, out);
    });
}

fn show_inner(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let s = view.strings;
    let content_w = (ui.available_width() - 10.).floor().max(1.);
    let mut slots = ControlSlots::default();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                .show(ui, |ui| {
                    ui.set_width(content_w);
                    ui.set_max_width(content_w);
                    if view.access.is_paused() {
                        view.show_paused_permission(ui, out);
                        return;
                    }
                    if matches!(view.access, super::AccessState::ScopedActive(_)) {
                        ui.horizontal(|ui| {
                            if c::button(
                                ui,
                                s.perm_manage_folders,
                                c::ButtonSpec {
                                    size: c::Size::Sm,
                                    icon: Some(c::Icon::Shield),
                                    ..c::ButtonSpec::variant(c::Variant::Secondary)
                                },
                            )
                            .clicked()
                            {
                                out.push(Op::Run(crate::commands::Command::PermissionGuide));
                            }
                        });
                    }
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
                    {
                        let cb = c::checkbox(ui, &mut show, s.auxiliary);
                        let cb_act = view.control_slot(
                            ui,
                            Panel::Volumes,
                            &mut slots,
                            cb.rect,
                            theme::Radius::CONTROL,
                        );
                        if cb.changed() {
                            out.push(Op::ShowRecovery(show));
                        } else if cb_act {
                            out.push(Op::ShowRecovery(!show));
                        }
                    }
                    for (&id, card) in &view.model.cards {
                        let is_rec = recovery(&card.mount.path);
                        let visible = show || !is_rec || view.model.filter.enabled.contains(&id);
                        if is_rec {
                            c::animated_reveal(ui, ("vol-rec", id), visible, |ui| {
                                volume_card(view, ui, id, card, content_w, &mut slots, out);
                            });
                        } else {
                            volume_card(view, ui, id, card, content_w, &mut slots, out);
                        }
                    }
                    presets(view, ui, &mut slots, out);
                });
        });
    ui.ctx()
        .data_mut(|d| d.insert_temp(panel_control_slots_key(Panel::Volumes), slots));
}
fn presets(view: &View, ui: &mut Ui, slots: &mut ControlSlots, out: &mut Vec<Op>) {
    let s = view.strings;

    let state = &view.model.filter.state;
    ui.horizontal(|ui| {
        c::strong(ui, s.presets);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let button = c::icon_button(ui, c::Icon::Settings, s.manage_filters, false);
            if button.clicked()
                || view.control_slot(
                    ui,
                    Panel::Volumes,
                    slots,
                    button.rect,
                    theme::Radius::CONTROL,
                )
            {
                out.push(Op::Run(crate::commands::Command::SearchTool(
                    crate::commands::SearchTool::Filters,
                )));
            }
        });
    });
    if let Some(library) = view.library {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::Vec2::splat(Space::XS);
            for f in library.filters() {
                let active = state
                    .filter
                    .as_ref()
                    .map_or(f.id == crate::unified::FilterId::All, |active| active == f);
                let label = filter_name(f, s);
                let chip = c::filter_chip(ui, label, active);
                let chip = if f.expression.is_empty() {
                    chip
                } else {
                    c::tooltip(chip, &f.expression)
                };
                if chip.clicked()
                    || view.control_slot(
                        ui,
                        Panel::Volumes,
                        slots,
                        chip.rect,
                        chip.rect.height() * 0.5,
                    )
                {
                    out.push(Action::Filter(f.id).op());
                }
            }
        });
    }
    let presets = [
        (s.code, "ext:rs;py;js;ts;swift;cpp;c;h;go;java"),
        (s.large, "file: size:>100mb"),
        (s.huge, "file: size:>1gb"),
        (
            s.hogs,
            "DerivedData | node_modules | /target/ | /Library/Caches/ | .dmg",
        ),
        (s.dataless, "dataless:"),
    ];
    {
        let group = &presets;
        c::small(ui, s.cleanup);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(Space::XS, Space::XS);
            for &(label, query) in group {
                let opts = view.model.filter.state.options;
                let active = view.model.filter.state.scope == crate::unified::Scope::Global
                    && view.model.filter.state.filter.is_none()
                    && view.model.filter.state.extension.is_none()
                    && view.model.filter.state.text == query
                    && !opts.case
                    && !opts.regex
                    && (!query.is_empty() || opts.directories != Some(true));
                let chip = c::filter_chip(ui, label, active);
                let chip = if query.is_empty() {
                    chip
                } else {
                    c::tooltip(chip, query)
                };
                if chip.clicked()
                    || view.control_slot(
                        ui,
                        Panel::Volumes,
                        slots,
                        chip.rect,
                        chip.rect.height() * 0.5,
                    )
                {
                    out.push(Op::Preset(query));
                }
            }
        });
    }
}

fn status(
    view: &View<'_>,
    ui: &mut Ui,
    id: fs_index::VolumeId,
    s: &crate::i18n::Strings,
    coord: &fs_macos::coordinator::IndexCoordinator,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let (label, tone) = match coord.state {
        State::Live => (
            format!("{} {}", grouped(coord.index.count()), s.items),
            Tone::Neutral,
        ),
        State::CatchingUp => (
            format!(
                "{} {} · {}",
                grouped(coord.index.count()),
                s.items,
                s.catching
            ),
            Tone::Warning,
        ),
        State::NeedsRescan => (
            format!("{} {} · {}", grouped(coord.index.count()), s.items, s.stale),
            Tone::Warning,
        ),
    };
    c::badge(ui, label, tone);
    let has_denials = !coord.denials.is_empty();
    let label_key = ui.id().with(("vol-denied-label", id));
    if has_denials {
        let label = format!(
            "{} · {}",
            s.denied_events,
            grouped(coord.denials.total_events() as usize)
        );
        ui.ctx().data_mut(|d| d.insert_temp(label_key, label));
    }
    c::animated_reveal(ui, ("vol-denied", id), has_denials, |ui| {
        let label = ui
            .ctx()
            .data(|d| d.get_temp::<String>(label_key))
            .unwrap_or_else(|| s.denied_events.to_owned());
        let btn = c::badge_button(ui, &label, Some(c::Icon::ChevronRight), Tone::Warning);
        if has_denials {
            let kb_act =
                view.control_slot(ui, Panel::Volumes, slots, btn.rect, btn.rect.height() * 0.5);
            let salt = (u64::from(id.0) << 48) ^ coord.denials.revision();
            let btn = c::tooltip_card(btn, salt, || {
                crate::app::denials::hover_card(&coord.denials, s)
            });
            if btn.clicked() || kb_act {
                out.push(Op::InspectDenials(id));
            }
        }
    });
}

fn mount_tooltip(mount: &fs_macos::volumes::Mount, path: &str, s: &crate::i18n::Strings) -> String {
    let fs = match mount.fs_type.as_str() {
        "" => None,
        "apfs" => Some("APFS".to_owned()),
        "hfs" => Some("HFS+".to_owned()),
        "exfat" => Some("exFAT".to_owned()),
        "msdos" => Some("FAT".to_owned()),
        "udf" => Some("UDF".to_owned()),
        "cd9660" => Some("ISO-9660".to_owned()),
        "smbfs" => Some("SMB".to_owned()),
        "ntfs" => Some("NTFS".to_owned()),
        other => Some(other.to_ascii_uppercase()),
    };
    match (fs, mount.read_only) {
        (Some(fs), true) => format!("{path} · {fs} · {}", s.read_only),
        (Some(fs), false) => format!("{path} · {fs}"),
        (None, true) => format!("{path} · {}", s.read_only),
        (None, false) => path.to_owned(),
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

#[cfg(test)]
mod tests {
    use super::mount_tooltip;
    use crate::{
        browser::{Card, Model},
        engine::VolumeFailure,
        i18n::Locale,
        panels::View,
    };
    use fs_index::VolumeId;
    use fs_macos::volumes::Mount;

    #[test]
    fn volume_error_card_renders_localized_callout_never_raw_os_error() {
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));
        let raw = anyhow::Error::new(std::io::Error::from_raw_os_error(22));
        let failure = VolumeFailure::from_error(&raw);
        let mut model = Model::default();
        model.cards.insert(
            VolumeId(0),
            Card {
                mount: Mount {
                    path: "/Volumes/esd2iso.BF302DE0".into(),
                    total: 6_668_324_864,
                    available: 0,
                    device: 5,
                    fs_type: "udf".into(),
                    read_only: true,
                },
                progress: None,
                failure: Some(failure),
            },
        );
        let sharing = crate::app::sharing::Sharing::new();
        let monitor = crate::app::events::Monitor::default();
        for locale in Locale::ALL {
            let s = locale.strings();
            let tip = mount_tooltip(
                &model.cards[&VolumeId(0)].mount,
                "/Volumes/esd2iso.BF302DE0",
                s,
            );
            assert!(tip.contains("UDF") && tip.contains(s.read_only), "{tip}");

            ui_kit::text::begin_capture(&ctx);
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(0.2),
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(260., 400.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let view = View {
                            sharing: &sharing,
                            events: crate::panels::events::View {
                                monitor: &monitor,
                                store: None,
                                drops: 0,
                                exporting: false,
                                strings: s,
                                focused: false,
                            },
                            model: &model,
                            widths: ui_kit::tokens::COLUMNS,
                            created_width: 140.,
                            show_created_column: false,
                            tree_name_width: None,
                            catalog: None,
                            strings: s,
                            table: &[],
                            access: crate::panels::AccessState::FullDisk,
                            focus: crate::app::navigation::PanelFocus::default(),
                            drag: crate::preferences::DragConfig::default(),
                            library: None,
                            can_paste_files: false,
                        };
                        let mut out = vec![];
                        super::show(&view, ui, &mut out);
                    });
                },
            );
            let captured = ui_kit::text::take_captured(&ctx).join(" ");
            assert!(
                captured.contains(s.vol_err_unsupported)
                    && captured.contains(s.vol_err_unsupported_desc),
                "{locale:?}: {captured}"
            );
            assert!(
                !captured.contains("os error 22") && !captured.contains("Invalid argument"),
                "{locale:?}: raw OS error leaked into card UI: {captured}"
            );
        }
    }

    fn denied_fixture() -> anyhow::Result<(tempfile::TempDir, crate::engine::Catalog, Model)> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().canonicalize()?;
        let mut coordinator = fs_macos::coordinator::IndexCoordinator::rescan_volume(
            fs_macos::apfs::volume(VolumeId(0), &root)?,
            &fs_macos::scanner::ScanProgress::default(),
        )?;
        for i in 0..8 {
            coordinator
                .denials
                .record_entry(fs_macos::denials::DeniedEntry {
                    path: std::path::PathBuf::from(format!("/private/var/root/item_{i}")),
                    reason: fs_macos::denials::DenialReason::RootOrDaemonOnly,
                    missing: fs_macos::denials::MissingPermission::AdministratorRoot,
                    source: fs_macos::denials::DenialSource::Journal,
                    errno: Some(13),
                    owner_uid: Some(0),
                    mode: Some(0o700),
                    sip_restricted: false,
                    occurrences: 2,
                    last_seen_us: 1_700_000_000_000_000 + i,
                });
        }
        let mut catalog = crate::engine::Catalog::default();
        catalog.volumes.insert(
            VolumeId(0),
            crate::engine::Loaded::for_test(coordinator, root.join("cache.idx")),
        );
        let mut model = Model::default();
        model.cards.insert(
            VolumeId(0),
            Card {
                mount: Mount {
                    path: root,
                    total: 100_000_000,
                    available: 50_000_000,
                    device: 1,
                    fs_type: "apfs".into(),
                    read_only: false,
                },
                progress: None,
                failure: None,
            },
        );
        Ok((tmp, catalog, model))
    }

    #[test]
    fn denied_badge_hovers_preview_list_and_clicks_to_inspect() -> anyhow::Result<()> {
        let (_tmp, catalog, model) = denied_fixture()?;
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(true, look.accent));
        let s = Locale::by_code("en").expect("en").strings();
        let sharing = crate::app::sharing::Sharing::new();
        let monitor = crate::app::events::Monitor::default();

        let run_frame = |time: f64,
                         events: Vec<egui::Event>|
         -> (Vec<String>, Vec<crate::browser::Op>, Option<egui::Rect>) {
            let mut out = vec![];
            let mut badge_rect = None;
            ui_kit::text::begin_capture(&ctx);
            let _ = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    events,
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(480., 500.),
                    )),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let view = View {
                            sharing: &sharing,
                            events: crate::panels::events::View {
                                monitor: &monitor,
                                store: None,
                                drops: 0,
                                exporting: false,
                                strings: s,
                                focused: false,
                            },
                            model: &model,
                            widths: ui_kit::tokens::COLUMNS,
                            created_width: 140.,
                            show_created_column: false,
                            tree_name_width: None,
                            catalog: Some(&catalog),
                            strings: s,
                            table: &[],
                            access: crate::panels::AccessState::FullDisk,
                            focus: crate::app::navigation::PanelFocus::default(),
                            drag: crate::preferences::DragConfig::default(),
                            library: None,
                            can_paste_files: false,
                        };
                        super::show(&view, ui, &mut out);
                    });
                    if let Some(slots) = ctx.data(|d| {
                        d.get_temp::<crate::app::navigation::ControlSlots>(
                            crate::app::navigation::panel_control_slots_key(
                                crate::commands::Panel::Volumes,
                            ),
                        )
                    }) {
                        badge_rect = slots.rects.get(2).copied();
                    }
                    ui_kit::layers::show_tooltip(ctx);
                },
            );
            (ui_kit::text::take_captured(&ctx), out, badge_rect)
        };

        let (_, _, rect) = run_frame(0.0, vec![]);
        let pos = rect.expect("denied badge control slot rect").center();
        let _ = run_frame(0.05, vec![egui::Event::PointerMoved(pos)]);
        let (hovered_text, _, _) = run_frame(0.60, vec![egui::Event::PointerMoved(pos)]);
        let joined = hovered_text.join(" ");
        assert!(joined.contains("..."), "expected ellipsis row: {joined}");
        assert!(
            joined.contains("+2 more"),
            "expected overflow count: {joined}"
        );

        let btn = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let _ = run_frame(0.65, vec![egui::Event::PointerMoved(pos), btn(true)]);
        let (_, ops, _) = run_frame(0.70, vec![btn(false)]);
        assert!(
            ops.iter()
                .any(|op| matches!(op, crate::browser::Op::InspectDenials(VolumeId(0)))),
            "clicking denied badge should emit Op::InspectDenials"
        );
        Ok(())
    }
}
