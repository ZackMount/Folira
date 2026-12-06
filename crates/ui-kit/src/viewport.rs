use crate::{
    components::{Icon, icon, icon_button},
    layers, macos,
    tiles::{Intent, Labels, Tiles},
    tokens::{self as theme, look, palette},
};
use egui::{Align, Context, Id, Layout, Sense, Ui, Vec2, ViewportId};
use std::hash::Hash;

#[derive(Clone, Copy)]
pub struct AuxiliarySpec<'a> {
    pub id_salt: &'a str,
    pub title: &'a str,
    pub window_title: &'a str,
    pub icon: Icon,
    pub default_size: [f32; 2],
    pub min_size: [f32; 2],
    pub resizable: bool,
    pub floating: bool,
    pub capture_keys: bool,
}

#[derive(Clone, Copy)]
struct AuxGeometry {
    /// Frozen size passed to `ViewportBuilder` while open so live resizing never fights `patch()`.
    builder_size: [f32; 2],
    /// Frozen position passed to `ViewportBuilder` while open.
    builder_pos: Option<[f32; 2]>,
    /// Latest observed size saved for the next open session.
    last_size: [f32; 2],
    /// Latest observed position saved for the next open session.
    last_pos: Option<[f32; 2]>,
    was_open: bool,
}

#[derive(Clone, Copy)]
struct WindowBarSpec<'a> {
    inset: f32,
    margin: f32,
    glyph: Icon,
    title: &'a str,
    dock_label: Option<&'a str>,
    resizable: bool,
}

fn size_changed(a: [f32; 2], b: [f32; 2]) -> bool {
    (a[0] - b[0]).abs() > 0.5 || (a[1] - b[1]).abs() > 0.5
}

fn track_viewport_geometry(ctx: &Context, size: &mut [f32; 2], pos: &mut Option<[f32; 2]>) {
    ctx.input(|i| {
        if let Some(r) = i.viewport().outer_rect {
            *pos = Some(r.min.into());
        }
        if let Some(r) = i.viewport().inner_rect
            && r.is_positive()
        {
            *size = r.size().into();
        }
    });
}

fn build_aux_viewport(spec: AuxiliarySpec<'_>, geo: AuxGeometry) -> egui::ViewportBuilder {
    let mut builder = macos::window()
        .with_title(spec.window_title)
        .with_inner_size(geo.builder_size)
        .with_min_inner_size(spec.min_size)
        .with_resizable(spec.resizable);
    if !spec.resizable {
        builder = builder.with_max_inner_size(spec.default_size);
    }
    if spec.floating {
        builder = builder.with_always_on_top();
    }
    if let Some(pos) = geo.builder_pos {
        builder = builder.with_position(pos);
    }
    builder
}

/// Host an auxiliary native macOS window (such as Preferences) using real `AppKit`
/// traffic-light buttons, native resizing, and the same Hyprland floating chrome
/// as the main workspace window.
pub fn auxiliary_window(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    open: &mut bool,
    mut body: impl FnMut(&mut Ui),
) {
    let geo_key = Id::new(("aux-window-geo", spec.id_salt));
    if !*open {
        ctx.data_mut(|d| {
            if let Some(geo) = d.get_temp_mut_or_default::<Option<AuxGeometry>>(geo_key) {
                geo.was_open = false;
            }
        });
        return;
    }
    let mut geo = ctx
        .data(|d| d.get_temp::<Option<AuxGeometry>>(geo_key).flatten())
        .unwrap_or(AuxGeometry {
            builder_size: spec.default_size,
            builder_pos: None,
            last_size: spec.default_size,
            last_pos: None,
            was_open: false,
        });
    if !geo.was_open {
        geo.builder_size = if spec.resizable {
            geo.last_size
        } else {
            spec.default_size
        };
        geo.builder_pos = geo.last_pos;
        geo.was_open = true;
    } else if !spec.resizable && size_changed(geo.builder_size, spec.default_size) {
        // Non-resizable adaptive sheets (e.g. FDA Guide switching Denied -> Granted)
        // intentionally resize to match their updated content size.
        geo.builder_size = spec.default_size;
    }
    let builder = build_aux_viewport(spec, geo);
    let mut closed = false;
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of(("aux-window", spec.id_salt)),
        builder,
        |ctx, _| {
            if ctx.input(|i| i.viewport().close_requested())
                || (!spec.capture_keys
                    && ctx.input_mut(|i| {
                        i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            || i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
                    }))
            {
                closed = true;
                return;
            }
            track_viewport_geometry(ctx, &mut geo.last_size, &mut geo.last_pos);
            let l = look(ctx);
            let inset = macos::align_named(
                spec.window_title,
                l.margin + theme::BAR / 2.,
                l.margin + theme::PAD,
            )
            .unwrap_or(76.);
            if spec.floating {
                macos::set_floating_named(spec.window_title);
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    layers::backdrop(ui);
                    let bounds = ui.max_rect().shrink(l.margin);
                    if !bounds.is_positive() {
                        return;
                    }
                    let (top, rest) = bounds.split_top_bottom_at_y(bounds.top() + theme::BAR);
                    let content = egui::Rect::from_min_max(
                        egui::pos2(rest.left(), rest.top() + l.gap),
                        rest.max,
                    );
                    paint_window_bar(
                        ui,
                        top,
                        WindowBarSpec {
                            inset,
                            margin: l.margin,
                            glyph: spec.icon,
                            title: spec.title,
                            dock_label: None,
                            resizable: spec.resizable,
                        },
                    );
                    if content.is_positive() {
                        let mut child = ui.new_child(
                            egui::UiBuilder::new()
                                .id_salt(("aux-body", spec.id_salt))
                                .max_rect(content)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        child.set_clip_rect(content);
                        body(&mut child);
                    }
                });
            layers::show_tooltip(ctx);
        },
    );
    if closed {
        geo.was_open = false;
        *open = false;
    }
    ctx.data_mut(|d| d.insert_temp(geo_key, Some(geo)));
}

fn paint_window_bar(ui: &mut Ui, top: egui::Rect, bar: WindowBarSpec<'_>) -> bool {
    let ctx = ui.ctx();
    let l = look(ctx);
    let p = palette(ctx);
    theme::shadow(ui.painter(), top);
    ui.painter().rect(
        top,
        l.rounding,
        p.base,
        (1., p.surface0),
        egui::StrokeKind::Inside,
    );
    let mut strip = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("window-bar")
            .max_rect(top)
            .layout(Layout::left_to_right(Align::Center)),
    );
    strip.set_clip_rect(top);
    strip.add_space((bar.inset - bar.margin + theme::PAD).max(0.));
    let (r, _) = strip.allocate_exact_size(Vec2::splat(theme::ICON), Sense::hover());
    icon(strip.painter(), r, bar.glyph, p.accent[0]);
    crate::text::label_role(&mut strip, bar.title, theme::TextRole::Body, true, p.text);
    let mut docked = false;
    strip.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(theme::Space::SM);
        if let Some(label) = bar.dock_label
            && icon_button(ui, Icon::Dock, label, false).clicked()
        {
            docked = true;
        }
        let drag = ui.allocate_response(ui.available_size(), Sense::click_and_drag());
        if drag.drag_started() {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if bar.resizable && drag.double_clicked() {
            let max = ui.ctx().input(|i| i.viewport().maximized == Some(true));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
        }
    });
    docked
}

fn paint_detached_card<P: Copy + Hash>(
    ui: &mut Ui,
    panel: P,
    rest: egui::Rect,
    padding: crate::tokens::TilePadding,
    body: &mut impl FnMut(P, &mut Ui),
) {
    let l = look(ui.ctx());
    let p = palette(ui.ctx());
    let card = egui::Rect::from_min_max(egui::pos2(rest.left(), rest.top() + l.gap), rest.max);
    if !card.is_positive() {
        return;
    }
    theme::shadow(ui.painter(), card);
    ui.painter().rect(
        card,
        l.rounding,
        p.base,
        (1., p.surface0),
        egui::StrokeKind::Inside,
    );
    let pad = match padding {
        crate::tokens::TilePadding::Flush => 1.,
        crate::tokens::TilePadding::Panel => theme::PAD,
    };
    let inner = card.shrink(pad);
    let mut sub = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("detached-body", panel))
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    sub.set_clip_rect(inner);
    body(panel, &mut sub);
}

impl<P: Copy + Eq + Hash + Send + Sync + 'static> Tiles<P> {
    pub(crate) fn windows_ui(
        &mut self,
        ctx: &Context,
        labels: Labels<'_>,
        describe: &impl Fn(P) -> (&'static str, Icon),
        padding: &impl Fn(P) -> crate::tokens::TilePadding,
        body: &mut impl FnMut(P, &mut Ui),
        actions: &mut Vec<Intent<P>>,
    ) {
        for w in &mut self.windows {
            let panel = w.panel;
            let (title, glyph) = describe(panel);
            let name = format!("{title} — {}", labels.application);
            let seed_key = Id::new(("detached-seed", panel));
            let (seed_size, seed_pos) =
                ctx.data_mut(|d| *d.get_temp_mut_or(seed_key, (w.size, w.position)));
            let mut builder = macos::window()
                .with_title(&name)
                .with_inner_size(seed_size)
                .with_min_inner_size([320., 240.]);
            if let Some(pos) = seed_pos {
                builder = builder.with_position(pos);
            }
            let mut docked = false;
            ctx.show_viewport_immediate(
                ViewportId::from_hash_of(("detached", panel)),
                builder,
                |ctx, _| {
                    if ctx.input(|i| i.viewport().close_requested()) {
                        actions.push(Intent::Dock(panel));
                        docked = true;
                        return;
                    }
                    track_viewport_geometry(ctx, &mut w.size, &mut w.position);
                    let l = look(ctx);
                    let inset = macos::align_named(
                        &name,
                        l.margin + theme::BAR / 2.,
                        l.margin + theme::PAD,
                    )
                    .unwrap_or(76.);
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            layers::backdrop(ui);
                            let bounds = ui.max_rect().shrink(l.margin);
                            if !bounds.is_positive() {
                                return;
                            }
                            let (top, rest) =
                                bounds.split_top_bottom_at_y(bounds.top() + theme::BAR);
                            if paint_window_bar(
                                ui,
                                top,
                                WindowBarSpec {
                                    inset,
                                    margin: l.margin,
                                    glyph,
                                    title,
                                    dock_label: Some(labels.dock),
                                    resizable: true,
                                },
                            ) {
                                actions.push(Intent::Dock(panel));
                                docked = true;
                            }
                            paint_detached_card(ui, panel, rest, padding(panel), body);
                        });
                    layers::show_tooltip(ctx);
                },
            );
            if docked {
                ctx.data_mut(|d| d.remove::<([f32; 2], Option<[f32; 2]>)>(seed_key));
            }
        }
    }
}
