use super::View;
use crate::{
    app::navigation::{ControlSlots, panel_control_slots_key},
    browser::{Op, bytes, created_date, date, ext, fraction, grouped, name, path},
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
    let val_role = if compact_value {
        theme::TextRole::MonoSmall
    } else {
        theme::TextRole::Mono
    };
    let label_w = ui_kit::text::measure_line(ui.ctx(), label, theme::TextRole::Body, false)
        .width_pt
        .ceil();
    let value_w = ui_kit::text::measure_line(ui.ctx(), value, val_role, false)
        .width_pt
        .ceil();
    if w < 200. || label_w + value_w + 14. > w {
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
    let row_h =
        (ui_kit::text::line_height(ui.ctx(), theme::TextRole::Body, false).ceil() + 4.).max(22.);
    ui.horizontal(|ui| {
        ui.set_min_height(row_h);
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
    let stage = ui.available_rect_before_wrap();
    let state_key = match view.model.selected.primary {
        None => 0_u64,
        Some(key) if view.catalog.is_some_and(|c| c.live(key)) => {
            ((u64::from(key.volume.0) << 32) | u64::from(key.entry.0)).wrapping_add(2)
        }
        Some(_) => 1_u64,
    };
    c::animated_content_fade(
        ui,
        ui.id().with("inspector-stage"),
        state_key,
        stage,
        |ui| show_inner(view, ui, out),
    );
}

fn show_inner(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    let strings = view.strings;

    let width_key = ui.id().with("inspector-last-w");
    let heading_id = ui.make_persistent_id("inspector-heading-h");
    let badges_id = ui.make_persistent_id("inspector-badges-h");
    let meta_id = ui.make_persistent_id("inspector-meta-h");
    let Some(key) = view.model.selected.primary else {
        ui.ctx().data_mut(|d| {
            d.insert_temp(
                panel_control_slots_key(Panel::Inspector),
                ControlSlots::default(),
            );
            d.remove::<f32>(width_key);
        });
        c::clear_flow_height(ui.ctx(), heading_id);
        c::clear_flow_height(ui.ctx(), badges_id);
        c::clear_flow_height(ui.ctx(), meta_id);
        if view.model.insights.results().is_some() {
            c::surface(ui, c::SurfaceKind::Canvas, Space::SM, |ui| {
                summaries(view, ui, out);
            });
            return;
        }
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
    let prev_w = ui.ctx().data(|d| d.get_temp::<f32>(width_key));
    ui.ctx().data_mut(|d| d.insert_temp(width_key, panel_w));
    // Snap 1:1 during live window or split-divider resize; animate smoothly when content
    // height changes between selections at a stable panel width.
    let animate = prev_w.is_some_and(|w| (w - panel_w).abs() <= 0.5);
    let mut slots = ControlSlots::default();
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(theme::FOCUS_RING_BLEED as i8))
                .show(ui, |ui| {
                    // Lock ScrollArea inner width strictly to the tile width so long filenames
                    // can never stretch cards or buttons past the right edge.
                    ui.set_width(panel_w);
                    ui.set_max_width(panel_w);
                    ui.spacing_mut().item_spacing.y = Space::SM;
                    header_block(
                        view,
                        ui,
                        &HeaderInput {
                            index,
                            id,
                            model,
                            panel_w,
                            animate,
                            heading_id,
                            badges_id,
                        },
                        &mut slots,
                        out,
                    );
                    meta_card(
                        ui,
                        &MetaCardInput {
                            strings,
                            index,
                            id,
                            model,
                            totals,
                            panel_w,
                            animate,
                            height_id: meta_id,
                        },
                    );
                    action_section(view, ui, key, panel_w, animate, &mut slots, out);
                    summaries(view, ui, out);
                });
        });
    ui.ctx()
        .data_mut(|d| d.insert_temp(panel_control_slots_key(Panel::Inspector), slots));
}

fn summaries(view: &View<'_>, ui: &mut Ui, out: &mut Vec<Op>) {
    use crate::app::search::{Action, ExportKind};
    let s = view.strings;
    let data = &view.model.insights;
    for (label, summary, source) in [
        (
            s.selected_items,
            data.coverage().copied(),
            ExportKind::Selection,
        ),
        (
            s.source_results,
            data.results().map(|r| r.summary),
            ExportKind::Results,
        ),
    ] {
        let Some(summary) = summary else {
            continue;
        };
        let result = source == ExportKind::Results;
        let space = if result {
            summary.direct
        } else {
            summary.covered
        };
        c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
            ui.horizontal(|ui| {
                c::strong(ui, label);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if c::icon_button(ui, c::Icon::Export, s.export_list, false).clicked() {
                        out.push(Action::Export(source).op());
                    }
                });
            });
            let counts = format!(
                "{} {}  ·  {} {}",
                grouped(summary.direct.files as usize),
                s.files,
                grouped(summary.directories as usize),
                s.folders
            );
            c::wrap_caption(ui, &counts, palette(ui.ctx()).subtext);
            c::small(
                ui,
                if result {
                    s.matched_files
                } else {
                    s.covered_space
                },
            );
            meta_row(ui, s.logical, &bytes(space.logical), None, true);
            meta_row(
                ui,
                s.allocated,
                &bytes(space.allocated),
                Some(s.allocated_estimate_tip.into()),
                true,
            );
        });
    }
}

struct HeaderInput<'a> {
    index: &'a fs_index::VolumeIndex,
    id: fs_index::EntryId,
    model: fs_index::Metadata,
    panel_w: f32,
    animate: bool,
    heading_id: egui::Id,
    badges_id: egui::Id,
}

fn header_block(
    view: &View<'_>,
    ui: &mut Ui,
    input: &HeaderInput<'_>,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    let strings = view.strings;
    let p = palette(ui.ctx());
    let HeaderInput {
        index,
        id,
        model,
        panel_w,
        animate,
        heading_id,
        badges_id,
    } = *input;
    let in_trash = crate::browser::is_in_trash(index, id);
    let full_path = path(index, id);
    let full = full_path.display().to_string();
    let is_dir = index.is_dir(id);
    c::animated_flow_height(ui, heading_id, animate, |ui| {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = Space::SM;
            let hero = c::paint_entry_hero_icon(ui, &full_path, is_dir, in_trash, 38.);
            let title_w = (panel_w - hero.width() - Space::SM).max(40.);
            ui.allocate_ui_with_layout(
                egui::vec2(title_w, hero.height()),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.set_width(title_w);
                    ui.set_max_width(title_w);
                    if in_trash {
                        c::wrap_heading_styled(ui, name(index, id), p.red, true);
                    } else {
                        c::wrap_heading(ui, name(index, id));
                    }
                },
            );
        });
    });
    ui.horizontal(|ui| {
        ui.set_max_width(panel_w);
        let copy_btn = c::icon_button(ui, c::Icon::Copy, strings.copy_path, false);
        if copy_btn.clicked()
            || view.control_slot(
                ui,
                Panel::Inspector,
                slots,
                copy_btn.rect,
                theme::Radius::CONTROL,
            )
        {
            out.push(Op::Run(Command::CopyPaths));
        }
        c::tooltip(c::truncate_label(ui, &full, p.subtext), &full);
    });
    c::animated_flow_height(ui, badges_id, animate, |ui| {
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
                (F::IS_HIDDEN, strings.hidden),
                (F::IS_DATALESS, strings.dataless),
                (F::IS_HARDLINK_DUP, strings.duplicate),
            ] {
                if model.flags.contains(flag) {
                    c::badge(ui, label, Tone::Warning);
                }
            }
            if in_trash {
                c::badge(ui, strings.trashed, Tone::Danger);
            }
            if view
                .model
                .refreshing_item
                .is_some_and(|key| key.entry == id && key.volume == index.volume.id)
            {
                c::badge(ui, strings.updating, Tone::Neutral);
            }
            if let Some(issue) = view
                .model
                .selected
                .primary
                .and_then(|key| view.model.issue_for(key))
            {
                c::badge(
                    ui,
                    crate::app::inspection::issue_label(issue, strings),
                    Tone::Warning,
                );
            }
        });
    });
}

struct MetaCardInput<'a> {
    strings: &'a crate::i18n::Strings,
    index: &'a fs_index::VolumeIndex,
    id: fs_index::EntryId,
    model: fs_index::Metadata,
    totals: fs_index::Totals,
    panel_w: f32,
    animate: bool,
    height_id: egui::Id,
}

fn meta_card(ui: &mut Ui, input: &MetaCardInput<'_>) {
    let MetaCardInput {
        strings,
        index,
        id,
        model,
        totals,
        panel_w,
        animate,
        height_id,
    } = *input;
    c::surface(ui, c::SurfaceKind::Inset, Space::MD, |ui| {
        let inner_w = (panel_w - Space::MD * 2.).max(1.);
        ui.set_width(inner_w);
        ui.set_max_width(inner_w);
        c::animated_flow_height(ui, height_id, animate, |ui| {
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
            for (label, value) in [
                (strings.created, created_date(model.created, strings)),
                (strings.modified, date(model.modified)),
            ] {
                meta_row(ui, label, &value, None, true);
            }
        });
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
    if !ui.is_enabled() {
        return;
    }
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

fn action_section(
    view: &View<'_>,
    ui: &mut Ui,
    key: fs_index::GlobalEntryId,
    panel_w: f32,
    animate: bool,
    slots: &mut ControlSlots,
    out: &mut Vec<Op>,
) {
    use crate::unified::Unavailable;
    let available = !matches!(
        view.model.issue_for(key),
        Some(Unavailable::Missing | Unavailable::Replaced)
    );
    c::animated_section(ui, "inspector-actions", available, animate, |ui| {
        let trash_state = view.menu_trash_state(key);
        actions(view, ui, view.strings, panel_w, trash_state, slots, out);
    });
}

fn actions(
    view: &View<'_>,
    ui: &mut Ui,
    strings: &crate::i18n::Strings,
    panel_w: f32,
    (any_trashed, all_trashed): (bool, bool),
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
    if any_trashed {
        render_action(
            view,
            ui,
            ActionSpec {
                icon: c::Icon::PutBack,
                label: strings.put_back,
                tip: None,
                variant: c::Variant::Secondary,
                cmd: Command::RestoreFromTrash,
            },
            w,
            slots,
            out,
        );
    }
    render_action(
        view,
        ui,
        ActionSpec {
            icon: c::Icon::Trash,
            label: if all_trashed {
                strings.delete_permanently
            } else {
                strings.trash
            },
            tip: None,
            variant: c::Variant::Danger,
            cmd: Command::Trash,
        },
        w,
        slots,
        out,
    );
}

#[cfg(test)]
mod tests {
    use super::c;
    use egui::{Pos2, RawInput, Rect, vec2};

    #[test]
    fn inspector_flow_height_animates_smoothly_is_interruptible_and_snaps_on_resize() {
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(false, look.accent));

        let run_frame = |time: f64, width: f32, content_h: f32, animate: bool| -> f32 {
            let mut below_y = 0.;
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 600.))),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.set_width(width);
                        let id = ui.make_persistent_id("test-flow");
                        c::animated_flow_height(ui, id, animate, |ui| {
                            ui.allocate_space(vec2(width, content_h));
                        });
                        below_y = ui.cursor().min.y;
                    });
                },
            );
            below_y
        };

        // Initial render establishes baseline height at 24 pt.
        let y0 = run_frame(1.0, 260., 24., false);
        // Switching to a tall wrapped filename (96 pt) glides below_y smoothly instead of snapping.
        let y1 = run_frame(1.02, 260., 96., true);
        let y2 = run_frame(1.05, 260., 96., true);
        assert!(
            y1 > y0 && y1 < y0 + 72.,
            "expected smooth growth: y0={y0}, y1={y1}"
        );
        assert!(
            y2 > y1 && y2 < y0 + 72.,
            "expected continued glide: y1={y1}, y2={y2}"
        );

        // Interrupt mid-flight back to 24 pt: reverses smoothly without teleporting or overshooting.
        let y3 = run_frame(1.08, 260., 24., true);
        let y4 = run_frame(1.16, 260., 24., true);
        let y_settled = run_frame(2.0, 260., 24., true);
        assert!(
            y3 < y2 + 12.,
            "interruption must not jump wildly: y2={y2}, y3={y3}"
        );
        assert!(
            y4 < y2 && y4 > y0 - 0.5,
            "expected smooth return: y4={y4}, y0={y0}"
        );
        assert!(
            (y_settled - y0).abs() < 0.25,
            "expected settled at baseline: {y_settled} vs {y0}"
        );

        // Live resize (`animate = false`) snaps 1:1 immediately.
        let y_snap = run_frame(2.02, 320., 80., false);
        assert!(
            (y_snap - (y0 + 56.)).abs() < 0.5,
            "expected 1:1 resize snap: {y_snap}"
        );
    }

    #[test]
    fn created_date_handles_unknown_without_1970_across_all_locales() {
        for locale in crate::i18n::Locale::ALL {
            let s = locale.strings();
            let unknown = crate::browser::created_date(fs_index::CREATED_UNKNOWN, s);
            assert_eq!(unknown, s.unknown);
            assert!(!unknown.contains("1970"));
            assert!(!unknown.contains("-9223372036854775808"));
            let known = crate::browser::created_date(1_735_689_600, s);
            assert_ne!(known, s.unknown);
            assert_ne!(known, "");
        }
    }
}
