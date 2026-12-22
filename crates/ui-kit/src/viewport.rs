mod adaptive;

use crate::{
    components::{Icon, icon, icon_button},
    layers, macos,
    tiles::{Intent, Labels, Tiles},
    tokens::{self as theme, look, palette},
};
use adaptive::{
    AuxGeometry, build_aux_viewport, close_aux_native, load_aux_geometry, prepare_aux_geometry,
    step_adaptive_height, track_viewport_geometry,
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
    /// Optional adaptive target height for resizable auxiliary windows (e.g. expanding About update notes).
    /// Smoothly springs downward when taller than the user's height and glides back when cleared.
    pub target_height: Option<f32>,
    pub resizable: bool,
    pub floating: bool,
    pub capture_keys: bool,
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

#[derive(Clone, Copy)]
struct DetachedSeed {
    size: [f32; 2],
    pos: Option<[f32; 2]>,
    presented_window: Option<isize>,
}

/// Returns `true` when an auxiliary window still needs a final close cleanup pass after `open`
/// flips to `false` externally.
#[must_use]
pub fn is_auxiliary_closing(ctx: &Context, id_salt: &str) -> bool {
    let geo_key = Id::new(("aux-window-geo", id_salt));
    ctx.data(|d| {
        d.get_temp::<Option<AuxGeometry>>(geo_key)
            .flatten()
            .is_some_and(|g| g.was_open)
    })
}

fn paint_sheet_background(ui: &Ui, setup: bool, backing_pixels: Option<f32>) {
    let p = palette(ui.ctx());
    let bg = if setup && p.dark {
        theme::mix(p.mantle, p.surface0, 0.6)
    } else {
        p.backdrop_bottom
    };
    // AppKit can show a taller crop before the next drawable is presented.
    // Only extend the opaque backing, never layout, clipping or hit regions.
    let mut canvas = ui.max_rect();
    if let Some(height) = backing_pixels {
        canvas.set_height(canvas.height().max(height / ui.ctx().pixels_per_point()));
    }
    let mut painter = ui.painter().clone();
    painter.set_clip_rect(canvas);
    painter.rect_filled(canvas, 0., bg);
}

fn setup_drag_region(ui: &mut Ui) {
    let top = ui
        .max_rect()
        .split_top_bottom_at_y(ui.max_rect().top() + 32.)
        .0;
    let drag = ui.interact(top, ui.make_persistent_id("setup-titlebar"), Sense::drag());
    if drag.drag_started() {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Host {
    Standard,
    Setup,
    Fading,
}
const AUX_PAINT: &str = "auxiliary-content";

fn requested_close(ctx: &Context, capture_keys: bool) -> bool {
    ctx.input(|i| i.viewport().close_requested())
        || (!capture_keys
            && !egui::Popup::is_any_open(ctx)
            && !crate::components::is_text_input_focused(ctx)
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                    || i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
            }))
}

fn configure_chrome(spec: AuxiliarySpec<'_>, setup: bool, l: theme::Look) -> f32 {
    let bar_h = l.bar_height();
    let inset = if setup {
        macos::setup_titlebar(spec.window_title);
        0.
    } else {
        macos::align_named(
            spec.window_title,
            l.margin + bar_h / 2.,
            l.margin + theme::PAD,
        )
        .unwrap_or(76.)
    };
    if spec.floating {
        macos::set_floating_named(spec.window_title);
    }
    inset
}

fn render_aux_viewport(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    geo: &mut AuxGeometry,
    host: Host,
    body: &mut impl FnMut(&mut Ui, &mut bool),
) -> bool {
    let setup = host == Host::Setup;
    let mut close_requested = requested_close(ctx, spec.capture_keys);
    track_viewport_geometry(ctx, &mut geo.last_size, &mut geo.last_pos);
    let l = look(ctx);
    let bar_h = l.bar_height();
    let inset = configure_chrome(spec, setup, l);
    if !close_requested {
        geo.presented_window =
            macos::present_named_animated(spec.window_title, geo.presented_window);
        // Never resize an auxiliary window while its entrance transition is in flight: let Frame 1
        // render and the fade settle before engaging adaptive height adjustments.
        if geo.presented_window.is_some() && !macos::is_named_presenting(spec.window_title) {
            step_adaptive_height(ctx, spec, geo);
        }
    }
    let native_close = close_requested;
    let mut paint = |ui: &mut Ui| {
        let backing = geo.presented_window.and_then(macos::backing_pixels);
        if setup || backing.is_some() {
            paint_sheet_background(ui, setup, backing);
        }
        if setup {
            setup_drag_region(ui);
            let mut keep_open = true;
            if close_requested {
                ui.disable();
            }
            body(ui, &mut keep_open);
            close_requested |= !keep_open;
            return;
        }
        layers::backdrop(ui);
        let bounds = ui.max_rect().shrink(l.margin);
        if !bounds.is_positive() {
            return;
        }
        let (top, rest) = bounds.split_top_bottom_at_y(bounds.top() + bar_h);
        let content =
            egui::Rect::from_min_max(egui::pos2(rest.left(), rest.top() + l.gap), rest.max);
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
            if close_requested {
                crate::layers::freeze(&mut child);
            }
            let mut keep_open = true;
            body(&mut child, &mut keep_open);
            if !keep_open {
                close_requested = true;
            }
        }
    };
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
            if host == Host::Fading {
                layers::retained(ui, AUX_PAINT, !native_close, |ui| {
                    if !native_close {
                        paint(ui);
                    }
                });
            } else {
                paint(ui);
            }
        });
    if close_requested {
        layers::clear_popups(ctx);
    } else {
        layers::show_tooltip(ctx);
    }
    close_requested
}

/// Host an auxiliary native macOS window (such as Preferences) using real `AppKit`
/// traffic-light buttons, native resizing, native macOS close transitions, and the same
/// Hyprland floating chrome as the main workspace window.
pub fn auxiliary_window(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    open: &mut bool,
    body: impl FnMut(&mut Ui, &mut bool),
) {
    auxiliary(ctx, spec, open, Host::Standard, body);
}

/// Keep the last painted content inert during the `AppKit` fade. The caller
/// continues hosting the window while `is_auxiliary_closing` is true.
pub fn fading_auxiliary_window(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    open: &mut bool,
    body: impl FnMut(&mut Ui, &mut bool),
) {
    auxiliary(ctx, spec, open, Host::Fading, body);
}

/// A setup sheet has a single close control and no workspace title strip.
pub fn setup_window(
    ctx: &Context,
    mut spec: AuxiliarySpec<'_>,
    open: &mut bool,
    body: impl FnMut(&mut Ui, &mut bool),
) {
    if *open && let Some(limit) = macos::setup_height_limit(spec.window_title) {
        let available = (limit / ctx.zoom_factor()).floor().max(spec.min_size[1]);
        spec.default_size[1] = spec.default_size[1].min(available);
        spec.target_height = spec.target_height.map(|h| h.min(available));
    }
    auxiliary(ctx, spec, open, Host::Setup, body);
}

fn auxiliary(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    open: &mut bool,
    host: Host,
    mut body: impl FnMut(&mut Ui, &mut bool),
) {
    let geo_key = Id::new(("aux-window-geo", spec.id_salt));
    let mut geo = load_aux_geometry(ctx, geo_key, spec);
    let id = ViewportId::from_hash_of(("aux-window", spec.id_salt));
    let rendered = *open;
    if rendered {
        prepare_aux_geometry(&mut geo, spec);
        let builder = build_aux_viewport(spec, &geo);
        let mut close = false;
        ctx.show_viewport_immediate(id, builder, |ctx, _| {
            close |= render_aux_viewport(ctx, spec, &mut geo, host, &mut body);
        });
        if close {
            *open = false;
        }
    }
    if !*open && geo.was_open {
        crate::components::release_transitions(ctx, id);
        let fading = host == Host::Fading && geo.fading(spec.window_title);
        if fading {
            if !rendered {
                let builder = build_aux_viewport(spec, &geo);
                ctx.show_viewport_immediate(id, builder, |ctx, _| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            layers::retained(ui, AUX_PAINT, false, |_| {});
                        });
                });
            }
        } else {
            close_aux_native(ctx, spec, &mut geo);
            if host == Host::Fading {
                layers::forget_retained(ctx, id, AUX_PAINT);
            }
        }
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

#[must_use]
pub fn detached_title(title: &str, application: &str) -> String {
    format!("{title} — {application}")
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
    sub.set_clip_rect(card.shrink(1.).intersect(ui.clip_rect()));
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
            let name = detached_title(title, labels.application);
            let seed_key = Id::new(("detached-seed", panel));
            let mut seed = ctx.data_mut(|d| {
                *d.get_temp_mut_or(
                    seed_key,
                    DetachedSeed {
                        size: w.size,
                        pos: w.position,
                        presented_window: None,
                    },
                )
            });
            let mut builder = macos::window()
                .with_title(&name)
                .with_inner_size(seed.size)
                .with_min_inner_size([320., 240.]);
            if let Some(pos) = seed.pos {
                builder = builder.with_position(pos);
            }
            let mut docked = false;
            let viewport = ViewportId::from_hash_of(("detached", panel));
            ctx.show_viewport_immediate(viewport, builder, |ctx, _| {
                if ctx.input(|i| i.viewport().close_requested()) {
                    actions.push(Intent::Dock(panel));
                    docked = true;
                }
                if !docked {
                    track_viewport_geometry(ctx, &mut w.size, &mut w.position);
                }
                let l = look(ctx);
                let bar_h = l.bar_height();
                let inset = macos::align_named(&name, l.margin + bar_h / 2., l.margin + theme::PAD)
                    .unwrap_or(76.);
                if !docked {
                    seed.presented_window =
                        macos::present_named_animated(&name, seed.presented_window);
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        layers::backdrop(ui);
                        let bounds = ui.max_rect().shrink(l.margin);
                        if !bounds.is_positive() {
                            return;
                        }
                        let (top, rest) = bounds.split_top_bottom_at_y(bounds.top() + bar_h);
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
            });
            if docked {
                crate::components::release_transitions(ctx, viewport);
                layers::forget_retained(ctx, viewport, panel);
                ctx.data_mut(|d| d.remove::<DetachedSeed>(seed_key));
            } else {
                ctx.data_mut(|d| d.insert_temp(seed_key, seed));
            }
        }
    }
}

#[test]
fn sheet_background_covers_the_drawable_without_expanding_layout_or_input() {
    use egui::{Pos2, Rect, vec2};

    let live = Rect::from_min_size(Pos2::ZERO, vec2(600., 368.));
    for scale in [1., 2.] {
        for dark in [false, true] {
            let ctx = Context::default();
            let look = theme::Look::default();
            let palette = theme::Palette::new(dark, look.accent);
            theme::apply(&ctx, look, palette);
            for height in [None, Some(360.), Some(625.), Some(757.)] {
                let mut input = egui::RawInput {
                    screen_rect: Some(live),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let output = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            let clip = ui.clip_rect();
                            paint_sheet_background(ui, true, height.map(|h| h * scale));
                            setup_drag_region(ui);
                            assert_eq!(ui.max_rect(), live);
                            assert_eq!(ui.clip_rect(), clip);
                        });
                });
                let expected =
                    Rect::from_min_size(Pos2::ZERO, vec2(600., height.unwrap_or(368.).max(368.)));
                let color = if dark {
                    theme::mix(palette.mantle, palette.surface0, 0.6)
                } else {
                    palette.backdrop_bottom
                };
                assert!(output.shapes.iter().any(|paint| {
                    matches!(&paint.shape, egui::Shape::Rect(rect) if rect.rect==expected && rect.fill==color)
                        && paint.clip_rect == expected
                }));
            }
        }
    }
}
