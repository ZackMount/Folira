use crate::{
    components::{Icon, icon, icon_button},
    layers, macos,
    motion::{ScalarTrack, Spring},
    tiles::{Intent, Labels, Tiles},
    tokens::{self as theme, look, palette},
};
use egui::{Align, Context, Id, Layout, Sense, Ui, Vec2, ViewportId};
use std::{
    hash::Hash,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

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

#[derive(Clone)]
struct AuxGeometry {
    /// Frozen size passed to `ViewportBuilder` while open so live resizing never fights `patch()`.
    builder_size: [f32; 2],
    /// Frozen position passed to `ViewportBuilder` while open.
    builder_pos: Option<[f32; 2]>,
    /// Latest observed size saved for the next open session.
    last_size: [f32; 2],
    /// Latest observed position saved for the next open session.
    last_pos: Option<[f32; 2]>,
    /// User's preferred baseline height restored when an adaptive `target_height` clears.
    user_height: f32,
    /// Last height applied programmatically by the adaptive height spring.
    last_applied_height: Option<f32>,
    /// Whether an adaptive height override is currently active.
    auto_height_active: bool,
    was_open: bool,
    presented_window: Option<isize>,
    /// Set while a GPU fade + scale dismiss animation is in flight so the viewport stays painted
    /// until `orderOut` completes (zero black flash).
    closing: Option<Arc<AtomicBool>>,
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

fn build_aux_viewport(spec: AuxiliarySpec<'_>, geo: &AuxGeometry) -> egui::ViewportBuilder {
    let mut builder = macos::window()
        .with_title(spec.window_title)
        .with_inner_size(geo.builder_size)
        .with_min_inner_size(spec.min_size)
        .with_resizable(spec.resizable);
    if !spec.resizable {
        let max_size = if spec.target_height.is_some() {
            [spec.default_size[0], 4096.]
        } else {
            spec.default_size
        };
        builder = builder.with_max_inner_size(max_size);
    }
    if spec.floating {
        builder = builder.with_always_on_top();
    }
    if let Some(pos) = geo.builder_pos {
        builder = builder.with_position(pos);
    }
    builder
}

fn reset_adaptive_height(ctx: &Context, id_salt: &str, geo: &mut AuxGeometry) {
    if geo.auto_height_active {
        geo.last_size[1] = geo.user_height;
        geo.auto_height_active = false;
        geo.last_applied_height = None;
        ScalarTrack::forget(ctx, Id::new(("aux-height-spring", id_salt)));
    }
}

fn step_adaptive_height(ctx: &Context, spec: AuxiliarySpec<'_>, geo: &mut AuxGeometry) {
    let spring_id = Id::new(("aux-height-spring", spec.id_salt));
    let current_h = geo.last_size[1].max(spec.min_size[1]);
    if !spec.resizable {
        let Some(req) = spec.target_height else {
            return;
        };
        let target_h = req.max(spec.min_size[1]);
        if !geo.auto_height_active && (target_h - current_h).abs() <= 1.0 {
            return;
        }
        let (anim_h, settled) =
            ScalarTrack::spring_tracked(ctx, spring_id, current_h, target_h, Spring::Layout);
        match macos::set_window_height_named(spec.window_title, anim_h, None) {
            macos::WindowHeightUpdate::Applied(actual) => {
                geo.last_size[1] = actual;
                geo.last_applied_height = Some(actual);
                let screen_capped = (actual - anim_h).abs() > 2.0 && anim_h > actual;
                if screen_capped {
                    let _ = ScalarTrack::spring_tracked_if(
                        ctx,
                        spring_id,
                        actual,
                        actual,
                        Spring::Layout,
                        false,
                    );
                }
                geo.auto_height_active = !settled && !screen_capped;
                if geo.auto_height_active {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
            macos::WindowHeightUpdate::UserControlled(live_h) => {
                geo.last_size[1] = live_h;
                geo.auto_height_active = false;
            }
            macos::WindowHeightUpdate::NotFound => {
                geo.auto_height_active = true;
                if !settled {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }
        return;
    }
    let desired = match spec.target_height {
        Some(req) => Some(req.max(geo.user_height).max(spec.min_size[1])),
        None if geo.auto_height_active => Some(geo.user_height.max(spec.min_size[1])),
        None => {
            geo.user_height = current_h;
            geo.last_applied_height = None;
            None
        }
    };
    let Some(target_h) = desired else {
        return;
    };
    if !geo.auto_height_active && (target_h - current_h).abs() <= 2.0 {
        geo.user_height = current_h;
        return;
    }
    let (anim_h, settled) =
        ScalarTrack::spring_tracked(ctx, spring_id, current_h, target_h, Spring::Scroll);
    let returning = spec.target_height.is_none();
    match macos::set_window_height_named(spec.window_title, anim_h, geo.last_applied_height) {
        macos::WindowHeightUpdate::Applied(actual) => {
            geo.last_size[1] = actual;
            let screen_capped = (actual - anim_h).abs() > 2.0 && anim_h > actual;
            if returning && (settled || screen_capped) {
                ScalarTrack::forget(ctx, spring_id);
                geo.auto_height_active = false;
                geo.last_applied_height = None;
            } else {
                geo.auto_height_active = true;
                geo.last_applied_height = Some(actual);
                if !settled && !screen_capped {
                    ctx.request_repaint();
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }
        macos::WindowHeightUpdate::UserControlled(live_h) => {
            ScalarTrack::forget(ctx, spring_id);
            geo.auto_height_active = false;
            geo.last_applied_height = None;
            geo.user_height = live_h.max(spec.min_size[1]);
            geo.last_size[1] = geo.user_height;
        }
        macos::WindowHeightUpdate::NotFound => {
            geo.auto_height_active = true;
            if !settled {
                ctx.request_repaint();
                ctx.request_repaint_of(ViewportId::ROOT);
            }
        }
    }
}

fn load_aux_geometry(ctx: &Context, geo_key: Id, spec: AuxiliarySpec<'_>) -> AuxGeometry {
    ctx.data(|d| d.get_temp::<Option<AuxGeometry>>(geo_key).flatten())
        .unwrap_or(AuxGeometry {
            builder_size: spec.default_size,
            builder_pos: None,
            last_size: spec.default_size,
            last_pos: None,
            user_height: spec.default_size[1],
            last_applied_height: None,
            auto_height_active: false,
            was_open: false,
            presented_window: None,
            closing: None,
        })
}

fn prepare_aux_geometry(geo: &mut AuxGeometry, spec: AuxiliarySpec<'_>) {
    if !geo.was_open {
        geo.builder_size = if spec.resizable {
            geo.last_size
        } else {
            spec.default_size
        };
        geo.builder_pos = geo.last_pos;
        geo.user_height = geo.builder_size[1];
        geo.last_applied_height = None;
        geo.auto_height_active = false;
        geo.was_open = true;
        geo.presented_window = None;
        geo.closing = None;
    } else if !spec.resizable
        && spec.target_height.is_none()
        && size_changed(geo.builder_size, spec.default_size)
    {
        // Non-resizable static sheets resize directly when no adaptive height spring is active.
        geo.builder_size = spec.default_size;
    }
}

fn finish_aux_close(ctx: &Context, id_salt: &str, geo: &mut AuxGeometry) {
    reset_adaptive_height(ctx, id_salt, geo);
    geo.was_open = false;
    geo.presented_window = None;
    geo.closing = None;
}

fn begin_aux_dismiss(ctx: &Context, spec: AuxiliarySpec<'_>, geo: &mut AuxGeometry) -> bool {
    if let Some(done) = &geo.closing {
        if done.load(Ordering::Acquire) {
            finish_aux_close(ctx, spec.id_salt, geo);
            return true;
        }
        return false;
    }
    let done = Arc::new(AtomicBool::new(false));
    let done_cb = done.clone();
    let root_ctx = ctx.clone();
    macos::dismiss_named_animated(spec.window_title, move || {
        done_cb.store(true, Ordering::Release);
        root_ctx.request_repaint_of(ViewportId::ROOT);
    });
    if done.load(Ordering::Acquire) {
        finish_aux_close(ctx, spec.id_salt, geo);
        return true;
    }
    geo.closing = Some(done);
    false
}

/// Returns `true` while an auxiliary window is still playing its GPU close transition so callers
/// keep driving [`auxiliary_window`] until `orderOut` finishes.
#[must_use]
pub fn is_auxiliary_closing(ctx: &Context, id_salt: &str) -> bool {
    let geo_key = Id::new(("aux-window-geo", id_salt));
    ctx.data(|d| {
        d.get_temp::<Option<AuxGeometry>>(geo_key)
            .flatten()
            .is_some_and(|g| g.closing.is_some() || g.was_open)
    })
}

struct AuxFrameOutcome {
    close_requested: bool,
}

fn render_aux_viewport(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    geo: &mut AuxGeometry,
    is_closing: bool,
    body: &mut impl FnMut(&mut Ui, &mut bool),
) -> AuxFrameOutcome {
    let mut close_requested = !is_closing
        && (ctx.input(|i| i.viewport().close_requested())
            || (!spec.capture_keys
                && !egui::Popup::is_any_open(ctx)
                && !crate::components::is_text_input_focused(ctx)
                && ctx.input_mut(|i| {
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                        || i.consume_key(egui::Modifiers::COMMAND, egui::Key::W)
                })));
    if !is_closing {
        track_viewport_geometry(ctx, &mut geo.last_size, &mut geo.last_pos);
        step_adaptive_height(ctx, spec, geo);
    }
    let l = look(ctx);
    let bar_h = l.bar_height();
    let inset = macos::align_named(
        spec.window_title,
        l.margin + bar_h / 2.,
        l.margin + theme::PAD,
    )
    .unwrap_or(76.);
    if spec.floating {
        macos::set_floating_named(spec.window_title);
    }
    if !is_closing && !close_requested {
        geo.presented_window =
            macos::present_named_animated(spec.window_title, geo.presented_window);
    }
    // Always paint full backdrop + UI even on the closing frame so eframe's black
    // immediate-viewport clear color never flashes through during GPU fade-out.
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ctx, |ui| {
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
                if is_closing || close_requested {
                    let op = child.opacity();
                    child.disable();
                    child.set_opacity(op);
                }
                let mut keep_open = true;
                body(&mut child, &mut keep_open);
                if !keep_open {
                    close_requested = true;
                }
            }
        });
    if !is_closing && !close_requested {
        layers::show_tooltip(ctx);
    }
    AuxFrameOutcome { close_requested }
}

/// Host an auxiliary native macOS window (such as Preferences) using real `AppKit`
/// traffic-light buttons, native resizing, zero-flash GPU open/close transitions, and the same
/// Hyprland floating chrome as the main workspace window.
pub fn auxiliary_window(
    ctx: &Context,
    spec: AuxiliarySpec<'_>,
    open: &mut bool,
    mut body: impl FnMut(&mut Ui, &mut bool),
) {
    let geo_key = Id::new(("aux-window-geo", spec.id_salt));
    let mut geo = load_aux_geometry(ctx, geo_key, spec);

    if *open && geo.closing.is_some() {
        // Reopened while a close transition was still in flight: reverse smoothly back in.
        geo.closing = None;
        geo.presented_window = None;
    }
    if *open {
        prepare_aux_geometry(&mut geo, spec);
    } else {
        if !geo.was_open && geo.closing.is_none() {
            return;
        }
        if begin_aux_dismiss(ctx, spec, &mut geo) {
            ctx.data_mut(|d| d.insert_temp(geo_key, Some(geo)));
            return;
        }
    }

    let is_closing = geo.closing.is_some();
    let builder = build_aux_viewport(spec, &geo);
    let mut outcome = AuxFrameOutcome {
        close_requested: false,
    };
    ctx.show_viewport_immediate(
        ViewportId::from_hash_of(("aux-window", spec.id_salt)),
        builder,
        |ctx, _| {
            outcome = render_aux_viewport(ctx, spec, &mut geo, is_closing, &mut body);
        },
    );
    if outcome.close_requested {
        *open = false;
        let _ = begin_aux_dismiss(ctx, spec, &mut geo);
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
                    }
                    if !docked {
                        track_viewport_geometry(ctx, &mut w.size, &mut w.position);
                    }
                    let l = look(ctx);
                    let bar_h = l.bar_height();
                    let inset =
                        macos::align_named(&name, l.margin + bar_h / 2., l.margin + theme::PAD)
                            .unwrap_or(76.);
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
                },
            );
            if docked {
                ctx.data_mut(|d| d.remove::<([f32; 2], Option<[f32; 2]>)>(seed_key));
            }
        }
    }
}
