mod table;
use super::{control_slot_with, control_text_slot_with};
use crate::{
    app::{
        events::{Action, Monitor},
        navigation::{ControlSlots, PanelFocus, panel_control_slots_key},
    },
    browser::{Op, bytes, grouped},
    commands::{Command, Panel},
    i18n::Strings,
};
use egui::{Align, Id, Mesh, Pos2, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use fs_events::{EventKind as Kind, EventStore, Source};
use std::sync::atomic::Ordering::Relaxed;
pub(super) use table::menu_body;
use ui_kit::{
    components::{self as c, pill},
    motion::ScalarTrack,
    text,
    theme::{self, look, palette},
    tokens::{Space, TextRole, Tone},
};

pub struct View<'a> {
    pub monitor: &'a Monitor,
    pub store: Option<&'a EventStore>,
    pub drops: u64,
    pub exporting: bool,
    pub strings: &'static Strings,
    pub focused: bool,
}
fn send(out: &mut Vec<Op>, action: Action) {
    out.push(Op::Event(action));
}
fn title(s: &Strings, kind: Kind) -> &'static str {
    match kind {
        Kind::Created => s.create,
        Kind::Modified => s.modify,
        Kind::Renamed | Kind::IoRename => s.rename,
        Kind::Removed | Kind::IoUnlink => s.remove,
        Kind::Metadata => s.metadata,
        Kind::Cloned => s.clone_event,
        Kind::DirCreated => s.create_dir,
        Kind::DirRemoved => s.remove_dir,
        Kind::IoRead => s.read_io,
        Kind::IoWrite => s.write_io,
        Kind::IoOpen => s.open,
        Kind::IoClose => s.close_io,
        Kind::IoStat => s.stat_io,
        Kind::IoFsync => s.sync_io,
        Kind::Rescan => s.rescan_event,
    }
}
fn tone(kind: Kind) -> Tone {
    match kind {
        Kind::Created | Kind::DirCreated => Tone::Success,
        Kind::Removed | Kind::DirRemoved | Kind::IoUnlink => Tone::Danger,
        Kind::Renamed | Kind::IoRename | Kind::Modified | Kind::IoWrite | Kind::Rescan => {
            Tone::Warning
        }
        Kind::Cloned | Kind::IoOpen | Kind::IoRead => Tone::Info,
        _ => Tone::Neutral,
    }
}

fn paint_spark_series(
    ctx: &egui::Context,
    paint: &egui::Painter,
    chart_id: Id,
    graph: Rect,
    rates: &[u64],
    smooth_peak: f32,
) -> Vec<Pos2> {
    let pal = palette(ctx);
    let step = graph.width() / 60.;
    let mut curve_pts = Vec::with_capacity(60);
    let mut area_mesh = Mesh::default();
    let fill_top = pal.accent[0].gamma_multiply(if pal.dark { 0.24 } else { 0.18 });
    let fill_bot = pal.accent[0].gamma_multiply(0.0);

    for (idx, &value) in rates.iter().enumerate() {
        let ratio = (value as f32 / smooth_peak).clamp(0., 1.);
        let anim = ScalarTrack::smooth(ctx, chart_id.with(idx), ratio);
        let left = graph.left() + idx as f32 * step;
        let bar_h = graph.height() * anim;
        let bar_rect = Rect::from_min_max(
            Pos2::new(left, graph.bottom() - bar_h.max(1.5)),
            Pos2::new(left + (step - 1.5).max(1.), graph.bottom()),
        );
        paint.rect_filled(
            bar_rect,
            1.5,
            if value == 0 && anim < 0.02 {
                pal.surface0
            } else {
                theme::mix(pal.surface1, pal.accent[0], 0.32 + 0.45 * anim)
            },
        );
        curve_pts.push(pos2(left + step * 0.45, graph.bottom() - bar_h.max(1.0)));
    }

    for pair in curve_pts.windows(2) {
        let start = pair[0];
        let end = pair[1];
        let base = area_mesh.vertices.len() as u32;
        area_mesh.colored_vertex(start, fill_top);
        area_mesh.colored_vertex(end, fill_top);
        area_mesh.colored_vertex(pos2(end.x, graph.bottom()), fill_bot);
        area_mesh.colored_vertex(pos2(start.x, graph.bottom()), fill_bot);
        area_mesh.add_triangle(base, base + 1, base + 2);
        area_mesh.add_triangle(base, base + 2, base + 3);
    }
    paint.add(Shape::mesh(area_mesh));
    paint.add(Shape::line(
        curve_pts.clone(),
        Stroke::new(1.5_f32, pal.accent[0]),
    ));
    curve_pts
}

fn spark(ui: &mut Ui, store: &EventStore, strings: &Strings) {
    let ctx = ui.ctx().clone();
    let rates = store.rates();
    let raw_peak = (*rates.iter().max().expect("60 buckets")).max(1);
    let chart_id = ui.id().with("event-spark");
    let smooth_peak = ScalarTrack::smooth(&ctx, chart_id.with("peak"), raw_peak as f32).max(1.0);
    let pal = palette(&ctx);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 72.), Sense::hover());
    let paint = ui.painter_at(rect);
    paint.rect_filled(rect, look(&ctx).rounding, pal.mantle);

    let graph = Rect::from_min_max(rect.min + vec2(114., 8.), rect.max - vec2(10., 8.));
    let step = graph.width() / 60.;
    let curve_pts = paint_spark_series(&ctx, &paint, chart_id, graph, &rates, smooth_peak);

    let hovered_bucket = response
        .hover_pos()
        .filter(|pos| graph.contains(*pos))
        .map(|pos| (((pos.x - graph.left()) / step).floor() as usize).min(59));
    let hover_alpha = ScalarTrack::hover(&ctx, chart_id.with("hover-on"), hovered_bucket.is_some());
    let focus_idx = hovered_bucket.unwrap_or(59);
    let focus_pt = curve_pts[focus_idx];
    if hover_alpha > 0.01 {
        let hx = ScalarTrack::smooth(&ctx, chart_id.with("hover-x"), focus_pt.x);
        let hy = ScalarTrack::smooth(&ctx, chart_id.with("hover-y"), focus_pt.y);
        paint.line_segment(
            [pos2(hx, graph.top()), pos2(hx, graph.bottom())],
            (1., pal.accent[0].gamma_multiply(0.55 * hover_alpha)),
        );
        paint.circle_filled(pos2(hx, hy), 3.5, pal.accent[0].gamma_multiply(hover_alpha));
    } else if let Some(&last) = curve_pts.last() {
        paint.circle_filled(last, 2.5, pal.accent[0]);
    }

    let shown_rate = rates[focus_idx];
    let left_col = Rect::from_min_max(
        rect.min + vec2(10., 8.),
        pos2(rect.left() + 110., rect.bottom() - 8.),
    );
    let (top_r, bot_r) = left_col.split_top_bottom_at_y(left_col.center().y);
    text::paint_line_sized(
        &paint,
        top_r,
        Align::Min,
        &format!("{} {}", grouped(shown_rate as usize), strings.rate),
        text::SizedSpec {
            size: look(&ctx).text_size + 1.5,
            mono: true,
            strong: true,
            truncate_width: Some(top_r.width()),
        },
        pal.text,
    );
    let sub_text = if let Some(idx) = hovered_bucket {
        format!(
            "-{}s · {} {}",
            59 - idx,
            strings.peak,
            grouped(raw_peak as usize)
        )
    } else {
        format!("{} {}", strings.peak, grouped(raw_peak as usize))
    };
    text::paint_truncated(
        &paint,
        bot_r,
        Align::Min,
        &sub_text,
        TextRole::MonoSmall,
        false,
        pal.subtext,
    );
    c::tooltip(response, strings.event_help);
}

impl View<'_> {
    pub fn show(&self, ui: &mut Ui, focus: PanelFocus, out: &mut Vec<Op>) {
        let s = self.strings;
        let Some(store) = self.store else {
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    panel_control_slots_key(Panel::Events),
                    ControlSlots::default(),
                );
            });
            c::empty_state(ui, c::Icon::Pulse, s.events, s.updating, None);
            if self.monitor.active()
                && !self.monitor.stopping
                && c::secondary(ui, s.stop_io).clicked()
            {
                send(out, Action::Run(Command::Deep));
            }
            return;
        };
        if ui_kit::macos::presentation() == ui_kit::macos::Presentation::Active
            && store.rates().iter().any(|&r| r > 0)
        {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(1));
        }
        c::surface(ui, c::SurfaceKind::Canvas, Space::SM, |ui| {
            let width = ui.available_width();
            if width >= 650. {
                ui.horizontal_top(|ui| {
                    let chart = (width * 0.29).clamp(240., 304.);
                    ui.allocate_ui_with_layout(
                        vec2(chart, 88.),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                                spark(ui, store, s);
                            });
                        },
                    );
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), 88.),
                        egui::Layout::top_down(Align::Min),
                        |ui| self.controls(ui, store, focus, out),
                    );
                });
            } else {
                c::surface(ui, c::SurfaceKind::Inset, Space::SM, |ui| {
                    spark(ui, store, s);
                });
                self.controls(ui, store, focus, out);
            }
        });
        ui.separator();
        let stage = ui.available_rect_before_wrap();
        let body_state = if self.monitor.invalid.is_some() {
            1_u64
        } else if store.is_empty() {
            2_u64
        } else {
            3_u64
        };
        c::animated_content_fade(
            ui,
            ui.id().with("events-body-stage"),
            body_state,
            stage,
            |ui| {
                if self.monitor.invalid.is_some() {
                    c::empty_state(
                        ui,
                        c::Icon::Pulse,
                        s.filter_error,
                        s.lint_invalid_regex,
                        None,
                    );
                } else if store.is_empty() {
                    c::empty_state(ui, c::Icon::Pulse, s.no_events, s.event_help, None);
                } else {
                    self.table(ui, store, out);
                }
            },
        );
    }
    fn controls(&self, ui: &mut Ui, store: &EventStore, focus: PanelFocus, out: &mut Vec<Op>) {
        let s = self.strings;
        let mut slots = ControlSlots::default();
        ui.spacing_mut().item_spacing.x = Space::XS;
        self.toolbar(ui, store, focus, &mut slots, out);
        self.filters(ui, focus, &mut slots, out);
        ui.horizontal_wrapped(|ui| {
            // Lock wrapped row cross-axis to button height so caption, badges, and info icon
            // share one exact vertical midpoint instead of drifting 5pt apart.
            ui.spacing_mut().interact_size.y = theme::BUTTON;
            let max_mb = (store.max_bytes() / (1024 * 1024)).max(1);
            c::caption(
                ui,
                format!(
                    "{} {} · {} {} ({} / {} MB) · {} {}",
                    grouped(store.len()),
                    s.results,
                    grouped(store.total()),
                    s.retained,
                    bytes(store.used_bytes() as u64),
                    max_mb,
                    grouped(store.evicted as usize),
                    s.evicted
                ),
                true,
            );
            if store.paused() {
                c::badge(
                    ui,
                    format!("{} {}", grouped(store.pending() as usize), s.pending),
                    Tone::Warning,
                );
            }
            if self.drops > 0 {
                c::badge(
                    ui,
                    format!("{} {}", grouped(self.drops as usize), s.dropped),
                    Tone::Danger,
                );
            }
            if self.deep_controls() {
                let info = c::icon_button(ui, c::Icon::Info, s.event_help, false);
                let popup_id = egui::Popup::default_response_id(&info);
                if control_slot_with(
                    ui,
                    focus,
                    Panel::Events,
                    &mut slots,
                    info.rect,
                    theme::Radius::CONTROL,
                ) {
                    egui::Popup::toggle_id(ui.ctx(), popup_id);
                }
                let shown = egui::Popup::menu(&info).show(|ui| self.stats(ui));
                ui_kit::layers::animate_popup(ui.ctx(), popup_id, shown.as_ref());
            }
        });
        ui.ctx()
            .data_mut(|d| d.insert_temp(panel_control_slots_key(Panel::Events), slots));
    }
    fn toolbar(
        &self,
        ui: &mut Ui,
        store: &EventStore,
        focus: PanelFocus,
        slots: &mut ControlSlots,
        out: &mut Vec<Op>,
    ) {
        let s = self.strings;
        let m = self.monitor;
        let slot = |ui: &Ui, slots: &mut ControlSlots, rect: Rect, r: f32| {
            control_slot_with(ui, focus, Panel::Events, slots, rect, r)
        };
        ui.horizontal_wrapped(|ui| {
            let pause_res = pill(
                ui,
                if store.paused() { s.resume } else { s.pause },
                store.paused(),
            );
            if pause_res.clicked() || slot(ui, slots, pause_res.rect, pause_res.rect.height() * 0.5)
            {
                send(out, Action::Run(Command::EventPause));
            }
            let follow_res = pill(ui, s.follow, m.follow.is_on());
            if follow_res.clicked()
                || slot(ui, slots, follow_res.rect, follow_res.rect.height() * 0.5)
            {
                send(out, Action::Run(Command::EventFollow));
            }
            let clear_res = c::tooltip(c::secondary(ui, s.clear), s.clear_events);
            if clear_res.clicked() || slot(ui, slots, clear_res.rect, theme::Radius::CONTROL) {
                send(out, Action::Run(Command::EventClear));
            }
            let export_on = !self.exporting && m.invalid.is_none();
            for (label, cmd) in [
                (s.export_csv, Command::ExportCsv),
                (s.export_json, Command::ExportJson),
            ] {
                let res = c::button(
                    ui,
                    label,
                    c::ButtonSpec {
                        enabled: export_on,
                        ..Default::default()
                    },
                );
                if res.clicked() || (slot(ui, slots, res.rect, theme::Radius::CONTROL) && export_on)
                {
                    send(out, Action::Run(cmd));
                }
            }
            let deep_res = c::tooltip(
                c::button(
                    ui,
                    if m.active() { s.stop_io } else { s.deep_short },
                    c::ButtonSpec {
                        variant: if m.active() {
                            c::Variant::Danger
                        } else {
                            c::Variant::Secondary
                        },
                        enabled: !m.stopping,
                        ..Default::default()
                    },
                ),
                s.deep,
            );
            if deep_res.clicked()
                || (slot(ui, slots, deep_res.rect, theme::Radius::CONTROL) && !m.stopping)
            {
                send(out, Action::Run(Command::Deep));
            }
            if m.active() {
                let badge_label = if m.stopping {
                    s.stopping
                } else if m.running() {
                    s.io_on
                } else {
                    s.authorizing
                };
                c::badge(ui, badge_label, Tone::Warning);
            }
        });
    }
    fn deep_controls(&self) -> bool {
        self.monitor.active() || self.monitor.stats.tracer.load(Relaxed) != 0
    }
    fn filters(&self, ui: &mut Ui, focus: PanelFocus, slots: &mut ControlSlots, out: &mut Vec<Op>) {
        let s = self.strings;
        let mut f = self.monitor.criteria.clone();
        ui.horizontal_wrapped(|ui| {
            let options = [
                (Source::Both, s.all),
                (Source::Journal, "FSEvents"),
                (Source::Deep, "fs_usage"),
            ];
            let shown = &options[..if self.deep_controls() { 3 } else { 2 }];
            let seg_start = ui.cursor().min;
            c::segmented(ui, &mut f.source, shown);
            let seg_h =
                (text::line_height(ui.ctx(), TextRole::Body, true).ceil() + 8.).max(theme::BUTTON);
            let seg_rect = Rect::from_min_max(
                seg_start,
                pos2(
                    ui.cursor().left() - ui.spacing().item_spacing.x,
                    seg_start.y + seg_h,
                ),
            );
            if control_slot_with(
                ui,
                focus,
                Panel::Events,
                slots,
                seg_rect,
                theme::Radius::CONTROL,
            ) {
                let pos = shown
                    .iter()
                    .position(|(src, _)| *src == f.source)
                    .unwrap_or(0);
                f.source = shown[(pos + 1) % shown.len()].0;
            }
            let path_edit = c::text_input(
                ui,
                &mut f.path,
                c::TextInputSpec {
                    width: 215.,
                    placeholder: s.event_path,
                    leading_icon: Some(c::Icon::Search),
                    clearable: true,
                    border_tone: self.monitor.invalid.is_some().then_some(Tone::Danger),
                    ..c::TextInputSpec::new("path-filter")
                },
            );
            control_text_slot_with(ui, focus, Panel::Events, slots, &path_edit);
            if self.monitor.focus_filter == crate::app::events::FilterFocus::Focus {
                path_edit.request_focus();
                send(out, Action::FilterFocused);
            }
            let rx = c::tooltip(c::mono_pill(ui, ".*", f.regex), s.regex);
            if rx.clicked()
                || control_slot_with(
                    ui,
                    focus,
                    Panel::Events,
                    slots,
                    rx.rect,
                    rx.rect.height() * 0.5,
                )
            {
                f.regex = !f.regex;
            }
            if self.deep_controls() {
                let proc_edit = c::text_input(
                    ui,
                    &mut f.process,
                    c::TextInputSpec {
                        width: 156.,
                        placeholder: s.process_filter,
                        clearable: true,
                        ..c::TextInputSpec::new("process-filter")
                    },
                );
                control_text_slot_with(ui, focus, Panel::Events, slots, &proc_edit);
            }
            self.event_type_filter(ui, focus, slots, &mut f.mask);
        });
        if f != self.monitor.criteria {
            send(out, Action::Filter(f));
        }
    }
    fn event_type_filter(
        &self,
        ui: &mut Ui,
        focus: PanelFocus,
        slots: &mut ControlSlots,
        mask: &mut u32,
    ) {
        let s = self.strings;
        let filter = c::icon_button(ui, c::Icon::Filter, s.event_type, *mask != 0);
        if control_slot_with(
            ui,
            focus,
            Panel::Events,
            slots,
            filter.rect,
            theme::Radius::CONTROL,
        ) {
            egui::Popup::toggle_id(ui.ctx(), egui::Popup::default_response_id(&filter));
        }
        let filter_popup_id = egui::Popup::default_response_id(&filter);
        let shown = egui::Popup::menu(&filter)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_width(300.);
                ui.horizontal_wrapped(|ui| {
                    if pill(ui, s.all, *mask == 0).clicked() {
                        *mask = 0;
                    }
                    for kind in Kind::ALL {
                        if !self.deep_controls()
                            && matches!(
                                kind,
                                Kind::IoRead
                                    | Kind::IoWrite
                                    | Kind::IoOpen
                                    | Kind::IoClose
                                    | Kind::IoStat
                                    | Kind::IoFsync
                                    | Kind::IoRename
                                    | Kind::IoUnlink
                            )
                        {
                            continue;
                        }
                        let label = match kind {
                            Kind::IoRename => "rename",
                            Kind::IoUnlink => "unlink",
                            _ => title(s, kind),
                        };
                        if pill(ui, label, *mask & kind.bit() != 0).clicked() {
                            *mask ^= kind.bit();
                        }
                    }
                });
            });
        ui_kit::layers::animate_popup(ui.ctx(), filter_popup_id, shown.as_ref());
    }
    fn stats(&self, ui: &mut Ui) {
        let s = self.strings;
        let stats = &self.monitor.stats;
        ui.horizontal_wrapped(|ui| {
            for (label, value) in [
                (s.skipped, &stats.invalid),
                (s.unsupported, &stats.unsupported),
                (s.unresolved, &stats.unresolved),
                (s.inaccessible, &stats.inaccessible),
                (s.excluded, &stats.excluded),
            ] {
                c::small(
                    ui,
                    format!("{label} {}", grouped(value.load(Relaxed) as usize)),
                );
            }
        });
    }
}
