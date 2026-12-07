use crate::{
    layers::{self, TooltipContent},
    motion::{DurationPreset, Easing, RectTrack, ScalarTrack, Spring},
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, Id, Rect, Response, Sense, StrokeKind, Ui, Vec2, pos2, vec2};
mod chrome;
mod color_picker;
mod forms;
mod icons;
mod keycaps;
mod reveal;
pub use chrome::{
    BreadcrumbFocus, NoticeCardSpec, NoticeOutcome, action_button_fill, drag_app_card, filter_chip,
    morph_icon_button, notice_card, path_breadcrumbs, path_breadcrumbs_focused, rotated_icon_at,
    status_chip, status_indicator, status_path_button, status_trailing_mono,
};
pub use color_picker::{
    ColorEdit, color_picker_inline, color_picker_inline_with_nav, color_swatch_button,
    palette_strip,
};
pub use forms::*;
pub use reveal::{animated_height, animated_height_measured};
mod table;
pub use icons::{
    Icon, file_icon_texture, icon, icon_fitted_ink, icon_fitted_width, icon_on_baseline,
    icon_transformed, image_bytes_texture,
};
pub use keycaps::{measure_shortcut_keys, shortcut_keys, shortcut_keys_at, shortcut_recorder};
pub use table::*;

fn ink(
    paint: &egui::Painter,
    rect: Rect,
    align: Align,
    text_str: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    text::paint_line(paint, rect, align, text_str, role, strong, color);
}

#[derive(Clone, Copy)]
pub enum SurfaceKind {
    Card,
    Inset,
    Elevated,
    Tinted(Tone),
    Canvas,
}
pub fn surface<T>(
    ui: &mut Ui,
    kind: SurfaceKind,
    padding: f32,
    body: impl FnOnce(&mut Ui) -> T,
) -> egui::InnerResponse<T> {
    let p = palette(ui.ctx());
    let mut frame = egui::Frame::new()
        .corner_radius(Radius::CARD)
        .inner_margin(padding);
    let (bg, edge) = match kind {
        SurfaceKind::Card => (p.base, p.surface0),
        SurfaceKind::Inset => (p.mantle, p.surface0),
        SurfaceKind::Elevated => {
            frame = frame.shadow(ui.visuals().window_shadow);
            (p.base, p.surface1)
        }
        SurfaceKind::Tinted(t) => {
            let style = p.tone(t);
            (style.bg, style.border)
        }
        SurfaceKind::Canvas => return frame.show(ui, body),
    };
    frame.fill(bg).stroke((1., edge)).show(ui, body)
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Variant {
    Primary,
    #[default]
    Secondary,
    Ghost,
    Danger,
}
#[derive(Clone, Copy, Default)]
pub enum Size {
    Sm,
    #[default]
    Md,
}
#[derive(Clone, Copy)]
pub struct ButtonSpec<'a> {
    pub variant: Variant,
    pub size: Size,
    pub icon: Option<Icon>,
    pub leading_dot: Option<Tone>,
    pub shortcut: Option<&'a str>,
    pub enabled: bool,
    pub monospace: bool,
}
impl Default for ButtonSpec<'_> {
    fn default() -> Self {
        Self {
            variant: Variant::Secondary,
            size: Size::Md,
            icon: None,
            leading_dot: None,
            shortcut: None,
            enabled: true,
            monospace: false,
        }
    }
}
impl ButtonSpec<'_> {
    #[must_use]
    pub fn variant(variant: Variant) -> Self {
        Self {
            variant,
            ..Self::default()
        }
    }
}
fn button_palette(p: tokens::Palette, variant: Variant) -> (Color32, Color32, Color32) {
    let danger = p.tone(Tone::Danger);
    match variant {
        Variant::Primary => (p.accent[0], mix(p.accent[0], p.text, 0.12), p.on_accent),
        Variant::Secondary => (p.surface0, p.surface1, p.text),
        Variant::Ghost => (Color32::TRANSPARENT, p.surface0, p.subtext),
        Variant::Danger => (danger.bg, mix(danger.bg, p.red, 0.14), danger.fg),
    }
}

pub fn button(ui: &mut Ui, label: impl AsRef<str>, spec: ButtonSpec<'_>) -> Response {
    let p = palette(ui.ctx());
    let (bg, hot, fg) = button_palette(p, spec.variant);
    let height = match spec.size {
        Size::Sm => 24.,
        Size::Md => 28.,
    };
    let role = if spec.monospace {
        TextRole::Mono
    } else {
        TextRole::Body
    };
    let strong = spec.variant == Variant::Primary;
    let label_str = label.as_ref();
    let text_w = text::measure_line(ui.ctx(), label_str, role, strong).width_pt;
    let hint_w = spec.shortcut.map_or(0., |v| {
        text::measure_line(ui.ctx(), v, TextRole::MonoSmall, false).width_pt + 14.
    });
    let lead = if spec.icon.is_some() {
        22.
    } else if spec.leading_dot.is_some() {
        14.
    } else {
        0.
    };
    let width = (20. + lead + text_w.ceil() + hint_w.ceil()).min(ui.max_rect().width());
    let (r, res) = ui.allocate_exact_size(
        vec2(width, height),
        if spec.enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("hover"),
        spec.enabled && (res.hovered() || res.has_focus()),
    );
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        spec.enabled && res.is_pointer_button_down_on(),
    );
    let mut paint = ui.painter_at(r.expand(0.5));
    if !spec.enabled {
        paint.multiply_opacity(0.5);
    }
    paint.rect_filled(
        r,
        Radius::CONTROL,
        mix(mix(bg, hot, hover), p.surface2, press * 0.25),
    );
    paint_button_lead(&paint, r, spec, p, fg);
    let mut content = r.shrink2(vec2(10., 0.));
    content.min.x += lead;
    if let Some(hint) = spec.shortcut {
        let hw = text::measure_line(ui.ctx(), hint, TextRole::MonoSmall, false).width_pt;
        ink(
            &paint,
            content,
            Align::Max,
            hint,
            TextRole::MonoSmall,
            false,
            fg,
        );
        content.max.x -= hw + 14.;
    }
    let fg_now = if spec.variant == Variant::Ghost {
        mix(fg, p.text, hover)
    } else {
        fg
    };
    let clipped = paint.with_clip_rect(content.intersect(paint.clip_rect()));
    if text_w > content.width() {
        text::paint_truncated(
            &clipped,
            content,
            Align::Min,
            label_str,
            role,
            strong,
            fg_now,
        );
        tooltip(res, label_str)
    } else {
        ink(
            &clipped,
            content,
            Align::Center,
            label_str,
            role,
            strong,
            fg_now,
        );
        res
    }
}
fn paint_button_lead(
    paint: &egui::Painter,
    r: Rect,
    spec: ButtonSpec<'_>,
    p: tokens::Palette,
    fg: Color32,
) {
    if let Some(g) = spec.icon {
        icon(
            paint,
            Rect::from_center_size(r.left_center() + vec2(18., 0.), Vec2::splat(16.)),
            g,
            fg,
        );
    } else if let Some(dot_tone) = spec.leading_dot {
        paint.circle_filled(r.left_center() + vec2(13., 0.), 3.2, p.tone(dot_tone).fg);
    }
}
pub fn secondary(ui: &mut Ui, label: impl AsRef<str>) -> Response {
    button(ui, label, ButtonSpec::default())
}
pub fn ghost(ui: &mut Ui, label: impl AsRef<str>) -> Response {
    button(
        ui,
        label,
        ButtonSpec {
            variant: Variant::Ghost,
            size: Size::Sm,
            ..ButtonSpec::default()
        },
    )
}
#[derive(Clone, Copy)]
pub struct MenuItemSpec<'a> {
    pub icon: Option<Icon>,
    /// When `Some(selected)`, reserves a consistent leading checkmark gutter for option menus.
    pub checked: Option<bool>,
    pub shortcut: Option<&'a str>,
    pub danger: bool,
    pub enabled: bool,
}
impl Default for MenuItemSpec<'_> {
    fn default() -> Self {
        Self {
            icon: None,
            checked: None,
            shortcut: None,
            danger: false,
            enabled: true,
        }
    }
}
/// Full-width macOS-style context menu row with optional leading SF Symbol and trailing shortcut.
pub fn menu_item(ui: &mut Ui, label: impl AsRef<str>, spec: MenuItemSpec<'_>) -> Response {
    let p = palette(ui.ctx());
    let text = label.as_ref();
    let width = ui.available_width().max(1.);
    let sense = if spec.enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, res) = ui.allocate_exact_size(vec2(width, 28.), sense);
    let hover = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("menu-hover"),
        spec.enabled && (res.hovered() || res.has_focus()),
    );
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("menu-press"),
        spec.enabled && res.is_pointer_button_down_on(),
    );
    let danger_tone = p.tone(Tone::Danger);
    let bg = if spec.danger {
        mix(danger_tone.bg, p.red.gamma_multiply(0.24), press * 0.45).gamma_multiply(hover)
    } else {
        mix(p.surface0, p.surface1, press * 0.45).gamma_multiply(hover)
    };
    if hover > 0.001 {
        ui.painter().rect_filled(r, Radius::CONTROL, bg);
    }
    let fg = if !spec.enabled {
        p.overlay
    } else if spec.danger {
        danger_tone.fg
    } else {
        p.text
    };
    let icon_fg = if !spec.enabled {
        p.overlay
    } else if spec.danger {
        danger_tone.fg
    } else {
        mix(p.subtext, p.text, hover)
    };
    let mut left_x = r.left() + 8.;
    if let Some(selected) = spec.checked {
        if selected {
            icon(
                ui.painter(),
                Rect::from_center_size(pos2(left_x + 7., r.center().y), Vec2::splat(14.)),
                Icon::Check,
                if spec.enabled { p.accent[0] } else { p.overlay },
            );
        }
        left_x += 22.;
    } else if let Some(glyph) = spec.icon {
        icon(
            ui.painter(),
            Rect::from_center_size(pos2(left_x + 7., r.center().y), Vec2::splat(14.)),
            glyph,
            icon_fg,
        );
        left_x += 22.;
    }
    let mut right_x = r.right() - 8.;
    if let Some(shortcut) = spec.shortcut.filter(|s| !s.is_empty()) {
        let sc_w = text::measure_line(ui.ctx(), shortcut, TextRole::MonoSmall, false)
            .width_pt
            .ceil();
        let sc_rect = Rect::from_min_max(pos2(right_x - sc_w, r.top()), pos2(right_x, r.bottom()));
        let sc_color = if spec.enabled { p.overlay } else { p.dim };
        text::paint_line(
            ui.painter(),
            sc_rect,
            Align::Max,
            shortcut,
            TextRole::MonoSmall,
            false,
            sc_color,
        );
        right_x = (sc_rect.left() - 10.).max(left_x + 1.);
    }
    let label_rect = Rect::from_min_max(pos2(left_x, r.top()), pos2(right_x, r.bottom()));
    let clipped = ui
        .painter()
        .with_clip_rect(label_rect.intersect(ui.clip_rect()));
    text::paint_truncated(
        &clipped,
        label_rect,
        Align::Min,
        text,
        TextRole::Body,
        spec.checked == Some(true),
        fg,
    );
    res
}
/// Compact 9 pt hairline divider for context menus (avoids egui's wide default separator gap).
pub fn menu_divider(ui: &mut Ui) {
    let p = palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), 9.), Sense::hover());
    let y = r.center().y.round();
    ui.painter().line_segment(
        [pos2(r.left() + 4., y), pos2(r.right() - 4., y)],
        (1., p.surface0),
    );
}
pub fn icon_button(ui: &mut Ui, which: Icon, label: &str, dot: bool) -> Response {
    icon_button_styled(ui, which, label, dot, false, true)
}
pub fn icon_button_enabled(ui: &mut Ui, which: Icon, label: &str, enabled: bool) -> Response {
    icon_button_styled(ui, which, label, false, false, enabled)
}
pub fn icon_button_danger(ui: &mut Ui, which: Icon, label: &str) -> Response {
    icon_button_styled(ui, which, label, false, true, true)
}
fn icon_button_styled(
    ui: &mut Ui,
    which: Icon,
    label: &str,
    dot: bool,
    danger_hover: bool,
    enabled: bool,
) -> Response {
    let p = palette(ui.ctx());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, res) = ui.allocate_exact_size(Vec2::splat(tokens::BUTTON), sense);
    let hover = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("icon"),
        enabled && (res.hovered() || res.has_focus()),
    );
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        enabled && res.is_pointer_button_down_on(),
    );
    let (bg_hot, fg_hot) = if danger_hover {
        let d = p.tone(Tone::Danger);
        (d.bg, d.fg)
    } else {
        (p.surface0, p.text)
    };
    let mut paint = ui.painter_at(r.expand(0.5));
    if !enabled {
        paint.multiply_opacity(0.45);
    }
    paint.rect_filled(
        r,
        Radius::CONTROL,
        mix(bg_hot, p.surface1, press * 0.35).gamma_multiply(hover),
    );
    icon(
        &paint,
        Rect::from_center_size(r.center(), Vec2::splat(tokens::ICON)),
        which,
        mix(p.subtext, fg_hot, hover),
    );
    if dot {
        paint.circle_filled(r.right_top() + vec2(-4., 4.), 3., p.red);
    }
    tooltip(res, label)
}
/// Attach a delayed, 80%->100% spring-animated native CoreText tooltip to any widget response.
pub fn tooltip(res: Response, text_str: impl Into<String>) -> Response {
    if res.hovered() && res.enabled() {
        layers::offer_tooltip(&res, 0, || TooltipContent::Plain(text_str.into()));
    }
    res
}
/// Attach a delayed, spring-animated structured tooltip card (e.g. Treemap hover details).
pub fn tooltip_card(
    res: Response,
    salt: u64,
    build: impl FnOnce() -> (String, Option<String>, Vec<(String, String)>),
) -> Response {
    if res.hovered() && res.enabled() {
        layers::offer_tooltip(&res, salt, || {
            let (title, subtitle, rows) = build();
            TooltipContent::Card {
                title,
                subtitle,
                rows,
            }
        });
    }
    res
}
pub fn pill(ui: &mut Ui, label: impl AsRef<str>, selected: bool) -> Response {
    chip(ui, label.as_ref(), selected, TextRole::Body, None)
}
pub fn mono_pill(ui: &mut Ui, label: &str, selected: bool) -> Response {
    chip(ui, label, selected, TextRole::Mono, None)
}
pub fn accent_pill(ui: &mut Ui, label: &str, colors: [Color32; 2], selected: bool) -> Response {
    chip(ui, label, selected, TextRole::Body, Some(colors))
}
fn chip(
    ui: &mut Ui,
    label: &str,
    selected: bool,
    role: TextRole,
    colors: Option<[Color32; 2]>,
) -> Response {
    let p = palette(ui.ctx());
    let tone = p.tone(Tone::Accent);
    let text_w = text::measure_line(ui.ctx(), label, role, selected).width_pt;
    let lead = if colors.is_some() { 16. } else { 0. };
    let w = (text_w.ceil() + 18. + lead).min(ui.max_rect().width());
    let (r, res) = ui.allocate_exact_size(vec2(w, tokens::BUTTON), Sense::click());
    let on = ScalarTrack::hover(ui.ctx(), res.id.with("selected"), selected);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        res.is_pointer_button_down_on(),
    );
    let paint = ui.painter_at(r);
    let radius = r.height() / 2.;
    let idle = mix(p.surface0, p.surface1, hover);
    paint.rect_filled(
        r,
        radius,
        mix(mix(idle, tone.bg, on), p.surface2, press * 0.2),
    );
    let mut text_rect = r;
    if let Some(pair) = colors {
        let dot = Rect::from_center_size(r.left_center() + vec2(14., 0.), Vec2::splat(10.));
        tokens::rounded_gradient(&paint, dot, 5., pair);
        paint.rect_stroke(
            dot,
            5.,
            (0.75, p.overlay.gamma_multiply(0.45)),
            StrokeKind::Inside,
        );
        tokens::gradient_border(
            &paint,
            r,
            radius,
            1.5,
            pair.map(|v| v.gamma_multiply(on)),
            0.,
        );
        text_rect.min.x += lead;
    } else {
        paint.rect_stroke(
            r,
            radius,
            (1., tone.border.gamma_multiply(on)),
            StrokeKind::Inside,
        );
    }
    let fg_color = mix(p.subtext, tone.fg, on);
    let inner = text_rect.shrink2(vec2(6., 0.));
    if text_w > inner.width() {
        let clipped = paint.with_clip_rect(inner.intersect(paint.clip_rect()));
        text::paint_truncated(&clipped, inner, Align::Min, label, role, selected, fg_color);
        tooltip(res, label)
    } else {
        ink(
            &paint,
            text_rect,
            Align::Center,
            label,
            role,
            selected,
            fg_color,
        );
        res
    }
}
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, current: &mut T, options: &[(T, &str)]) -> bool {
    let p = palette(ui.ctx());
    let mut changed = false;
    let group_id = ui.make_persistent_id(options.iter().fold(0x9e37_79b9_u64, |acc, (_, lbl)| {
        acc.wrapping_mul(31).wrapping_add(lbl.len() as u64)
    }));
    egui::Frame::new()
        .inner_margin(2.)
        .corner_radius(10.)
        .fill(p.mantle)
        .stroke((1., p.surface0))
        .show(ui, |ui| {
            let origin = ui.cursor().min;
            let mut rects = Vec::with_capacity(options.len());
            let mut hovers = Vec::with_capacity(options.len());
            let mut active_idx = 0usize;
            let opt_h = (tokens::BUTTON - 4.)
                .max(text::line_height(ui.ctx(), TextRole::Body, true).ceil() + 4.);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.;
                for (i, &(value, label)) in options.iter().enumerate() {
                    let w = text::measure_line(ui.ctx(), label, TextRole::Body, true)
                        .width_pt
                        .ceil()
                        + 22.;
                    let (r, res) = ui.allocate_exact_size(vec2(w, opt_h), Sense::click());
                    if res.clicked() && *current != value {
                        *current = value;
                        changed = true;
                    }
                    if *current == value {
                        active_idx = i;
                    }
                    let h = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
                    rects.push((r, value, label));
                    hovers.push(h);
                }
            });
            if rects.is_empty() {
                return;
            }
            let paint = ui.painter();
            for (i, &(r, value, _)) in rects.iter().enumerate() {
                if *current != value && hovers[i] > 0.001 {
                    paint.rect_filled(
                        r,
                        Radius::CONTROL,
                        p.surface0.gamma_multiply(0.55 * hovers[i]),
                    );
                }
            }
            // Track active thumb in container-local coordinates so outer modal/tile motion never lags it.
            let target_local = rects[active_idx].0.translate(-origin.to_vec2());
            let tracked = RectTrack::spring(
                ui.ctx(),
                group_id.with("thumb"),
                target_local,
                true,
                Spring::Smooth,
            )
            .translate(origin.to_vec2());
            if !p.dark {
                paint.add(
                    egui::epaint::Shadow {
                        offset: [0, 1],
                        blur: 4,
                        spread: 0,
                        color: p.shadow,
                    }
                    .as_shape(tracked, Radius::CONTROL),
                );
            }
            paint.rect(
                tracked,
                Radius::CONTROL,
                p.elevated_control,
                (1., if p.dark { p.surface2 } else { p.surface0 }),
                StrokeKind::Inside,
            );
            for &(r, value, label) in &rects {
                let selected = *current == value;
                let on = ScalarTrack::hover(ui.ctx(), group_id.with(("seg", label)), selected);
                let fg = mix(p.subtext, p.text, on);
                ink(paint, r, Align::Center, label, TextRole::Body, selected, fg);
            }
        });
    changed
}
fn toggle(ui: &mut Ui, on: &mut bool, label: &str, slider: bool) -> Response {
    let p = palette(ui.ctx());
    let w = if slider { 34. } else { 18. };
    let text_w = if label.is_empty() {
        0.
    } else {
        text::measure_line(ui.ctx(), label, TextRole::Body, false)
            .width_pt
            .ceil()
    };
    let width = w + if label.is_empty() {
        0.
    } else {
        text_w + Space::SM + 4.
    };
    let (r, mut res) =
        ui.allocate_exact_size(vec2(width.min(ui.available_width()), 22.), Sense::click());
    if res.clicked() {
        *on = !*on;
        res.mark_changed();
    }
    let t = ScalarTrack::hover(ui.ctx(), res.id.with("on"), *on);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let track = Rect::from_center_size(r.left_center() + vec2(w / 2., 0.), vec2(w, 18.));
    let paint = ui.painter_at(r);
    let active_fill = p.accent[0];
    let idle_fill = if p.dark {
        mix(p.surface0, p.surface1, hover * 0.55)
    } else {
        mix(p.surface1, p.surface2, hover * 0.5)
    };
    let track_radius = if slider { 9. } else { 5. };
    paint.rect_filled(track, track_radius, mix(idle_fill, active_fill, t));
    if p.dark && t < 0.999 {
        paint.rect_stroke(
            track,
            track_radius,
            (1., p.surface1.gamma_multiply(1. - t)),
            StrokeKind::Inside,
        );
    }
    if slider {
        let stretch = (1. - (2. * t - 1.).abs()) * 3.0;
        let knob_w = 14. + stretch;
        let cx = track.left() + 9. + 16. * t;
        let knob = Rect::from_center_size(egui::pos2(cx, track.center().y), vec2(knob_w, 14.));
        paint.add(
            egui::epaint::Shadow {
                offset: [0, 1],
                blur: 3,
                spread: 0,
                color: p.shadow,
            }
            .as_shape(knob, 7.),
        );
        // On very bright active tracks (e.g. pure-white high-contrast monochrome or pastel pink
        // in dark mode), glide the knob toward `on_accent` so it stays high-contrast in both states.
        let knob_fill = if egui::Rgba::from(active_fill).intensity() > 0.60 {
            mix(p.switch_knob, p.on_accent, t)
        } else {
            p.switch_knob
        };
        paint.rect_filled(knob, 7., knob_fill);
    } else {
        icon(
            &paint,
            track.shrink(2.),
            Icon::Check,
            p.on_accent.gamma_multiply(t),
        );
    }
    if !label.is_empty() {
        let mut label_rect = r;
        label_rect.min.x += w + Space::SM;
        ink(
            &paint,
            label_rect,
            Align::Min,
            label,
            TextRole::Body,
            false,
            p.text,
        );
    }
    if label.is_empty() {
        res
    } else {
        tooltip(res, label)
    }
}
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    toggle(ui, on, label, true)
}
pub fn checkbox(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    toggle(ui, on, label, false)
}
#[derive(Clone, Copy)]
pub struct TextInputSpec<'a> {
    pub id: Id,
    pub placeholder: &'a str,
    pub leading_icon: Option<Icon>,
    pub clearable: bool,
    pub password: bool,
    pub monospace: bool,
    pub width: f32,
}
impl TextInputSpec<'_> {
    pub fn new(id: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(id),
            placeholder: "",
            leading_icon: None,
            clearable: false,
            password: false,
            monospace: false,
            width: f32::INFINITY,
        }
    }
}
pub fn text_input(ui: &mut Ui, text_value: &mut String, spec: TextInputSpec<'_>) -> Response {
    let p = palette(ui.ctx());
    let id = ui.make_persistent_id(spec.id);
    let t = ScalarTrack::hover(ui.ctx(), id.with("focus"), ui.memory(|m| m.has_focus(id)));
    let width = spec.width.min(ui.available_width()).max(40.);
    let frame = egui::Frame::new()
        .fill(p.crust)
        .corner_radius(Radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(7, 0))
        .show(ui, |ui| {
            ui.set_width((width - 14.).max(24.));
            ui.spacing_mut().interact_size.y = tokens::BUTTON;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = Space::XS;
                if let Some(g) = spec.leading_icon {
                    glyph(ui, g, mix(p.overlay, p.accent[0], t * 0.7));
                }
                let clear = spec.clearable && !text_value.is_empty();
                let width = (ui.available_width() - if clear { 30. } else { 0. }).max(8.);
                let role = if spec.monospace {
                    TextRole::Mono
                } else {
                    TextRole::Body
                };
                let mut edit = ui.add(
                    egui::TextEdit::singleline(text_value)
                        .id(id)
                        .frame(false)
                        .font(role.id(ui.ctx()))
                        .password(spec.password)
                        .hint_text(spec.placeholder)
                        .desired_width(width),
                );
                if clear && icon_button(ui, Icon::Close, "×", false).clicked() {
                    text_value.clear();
                    edit.mark_changed();
                    edit.request_focus();
                }
                edit
            })
            .inner
        });
    ui.painter().rect_stroke(
        frame.response.rect,
        Radius::CONTROL,
        (1. + 0.5 * t, mix(p.surface1, p.accent[0], t)),
        StrokeKind::Inside,
    );
    record_text_input(ui.ctx(), id, frame.response.rect);
    frame.inner
}

#[derive(Clone, Copy)]
pub struct TextAreaSpec {
    pub id: Id,
    pub monospace: bool,
    pub min_rows: usize,
    pub max_height: f32,
}

impl TextAreaSpec {
    pub fn new(id_salt: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(id_salt),
            monospace: true,
            min_rows: 10,
            max_height: 300.,
        }
    }
}

pub fn text_area(ui: &mut Ui, text_value: &mut String, spec: TextAreaSpec) -> Response {
    let p = palette(ui.ctx());
    let id = ui.make_persistent_id(spec.id);
    let t = ScalarTrack::hover(ui.ctx(), id.with("focus"), ui.memory(|m| m.has_focus(id)));
    let width = ui.available_width().max(80.);
    let role = if spec.monospace {
        TextRole::Mono
    } else {
        TextRole::Body
    };
    let frame = egui::Frame::new()
        .fill(p.crust)
        .corner_radius(Radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width((width - 20.).max(40.));
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .max_height(spec.max_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::multiline(text_value)
                            .id(id)
                            .frame(false)
                            .font(role.id(ui.ctx()))
                            .desired_rows(spec.min_rows)
                            .desired_width(f32::INFINITY)
                            .lock_focus(false),
                    )
                })
                .inner
        });
    ui.painter().rect_stroke(
        frame.response.rect,
        Radius::CONTROL,
        (1. + 0.5 * t, mix(p.surface1, p.accent[0], t)),
        StrokeKind::Inside,
    );
    record_text_input(ui.ctx(), id, frame.response.rect);
    frame.inner
}
pub fn glyph(ui: &mut Ui, g: Icon, color: Color32) {
    let (r, _response) = ui.allocate_exact_size(Vec2::splat(tokens::ICON), Sense::hover());
    icon(ui.painter(), r, g, color);
}
pub fn badge(ui: &mut Ui, text_str: impl AsRef<str>, tone: Tone) -> Response {
    let label = text_str.as_ref();
    let w = text::measure_line(ui.ctx(), label, TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 14.;
    let (r, res) = ui.allocate_exact_size(vec2(w.min(ui.available_width()), 20.), Sense::hover());
    badge_at(ui, r, label, tone);
    res
}
pub fn badge_at(ui: &Ui, r: Rect, text_str: &str, tone: Tone) {
    let t = palette(ui.ctx()).tone(tone);
    let paint = ui.painter_at(r);
    paint.rect(r, r.height() / 2., t.bg, (1., t.border), StrokeKind::Inside);
    ink(
        &paint,
        r,
        Align::Center,
        text_str,
        TextRole::MonoSmall,
        false,
        t.fg,
    );
}
pub fn badge_compact_at(ui: &Ui, cell: Rect, text_str: &str, tone: Tone) {
    let w = (text::measure_line(ui.ctx(), text_str, TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        + 14.)
        .min((cell.width() - 8.).max(20.));
    let r = Rect::from_min_size(
        egui::pos2(cell.left() + 4., cell.center().y - 10.),
        vec2(w, 20.),
    );
    badge_at(ui, r, text_str, tone);
}
pub fn status_dot(ui: &mut Ui, tone: Tone) {
    let (r, _res) = ui.allocate_exact_size(Vec2::splat(8.), Sense::hover());
    ui.painter()
        .circle_filled(r.center(), 3., palette(ui.ctx()).tone(tone).fg);
}
const KB_FOCUS_VISIBLE_KEY: &str = "ui-kit-kb-focus-visible";

#[derive(Default, Clone)]
struct TextInputRegistry {
    last_pass: u64,
    prev: Vec<(Id, Rect)>,
    cur: Vec<(Id, Rect)>,
}

fn text_input_registry_key(ctx: &egui::Context) -> Id {
    Id::new(("ui-kit-text-input-registry", ctx.viewport_id()))
}

fn record_text_input(ctx: &egui::Context, id: Id, frame_rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    let key = text_input_registry_key(ctx);
    ctx.data_mut(|d| {
        let mut reg = d.get_temp::<TextInputRegistry>(key).unwrap_or_default();
        if reg.last_pass != pass {
            reg.prev = std::mem::take(&mut reg.cur);
            reg.last_pass = pass;
        }
        if let Some(slot) = reg.cur.iter_mut().find(|(existing, _)| *existing == id) {
            slot.1 = frame_rect;
        } else {
            reg.cur.push((id, frame_rect));
        }
        d.insert_temp(key, reg);
    });
}

/// Returns `true` when `id` belongs to a rendered [`text_input`] (or [`numeric_input`]) in this viewport.
#[must_use]
pub fn is_text_input_id(ctx: &egui::Context, id: Id) -> bool {
    let key = text_input_registry_key(ctx);
    ctx.data(|d| {
        d.get_temp::<TextInputRegistry>(key).is_some_and(|reg| {
            reg.cur.iter().any(|(x, _)| *x == id) || reg.prev.iter().any(|(x, _)| *x == id)
        })
    })
}

/// Returns `true` only when egui keyboard focus currently sits inside a real [`text_input`] widget,
/// never on buttons, switches, or pills.
#[must_use]
pub fn is_text_input_focused(ctx: &egui::Context) -> bool {
    ctx.memory(egui::Memory::focused)
        .is_some_and(|id| is_text_input_id(ctx, id))
}

/// Returns the outer visual frame rect recorded for a [`text_input`] widget.
#[must_use]
pub fn text_input_frame_rect(ctx: &egui::Context, id: Id) -> Option<Rect> {
    let key = text_input_registry_key(ctx);
    ctx.data(|d| {
        d.get_temp::<TextInputRegistry>(key).and_then(|reg| {
            reg.cur
                .iter()
                .chain(reg.prev.iter())
                .find(|(x, _)| *x == id)
                .map(|(_, r)| *r)
        })
    })
}

/// Mark whether keyboard focus rings (`:focus-visible` style) should be rendered.
pub fn set_keyboard_focus_visible(ctx: &egui::Context, visible: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new(KB_FOCUS_VISIBLE_KEY), visible));
}

#[must_use]
pub fn keyboard_focus_visible(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(KB_FOCUS_VISIBLE_KEY)))
        .unwrap_or(false)
}

/// Paint a crisp double-contrast keyboard focus ring around `rect` so focused buttons, pills,
/// chips, and switches remain unmistakable even on high-contrast monochrome surfaces.
pub fn focus_ring(painter: &egui::Painter, rect: Rect, radius: f32, p: tokens::Palette) {
    let halo = rect.expand(1.0);
    let ring = rect.expand(2.5);
    painter.rect_stroke(
        halo,
        radius + 1.0,
        (1.5, p.base.gamma_multiply(0.92)),
        StrokeKind::Outside,
    );
    painter.rect_stroke(ring, radius + 2.5, (2.0, p.accent[0]), StrokeKind::Inside);
}

/// Paint [`focus_ring`] when `focused` is true and keyboard navigation is active.
pub fn paint_focus_ring_if(ui: &Ui, rect: Rect, radius: f32, focused: bool) {
    if focused && keyboard_focus_visible(ui.ctx()) {
        // Expand clip slightly so full-width buttons flush with a ScrollArea keep all 4 ring edges even.
        let paint = ui.painter().with_clip_rect(ui.clip_rect().expand(3.0));
        focus_ring(&paint, rect, radius, palette(ui.ctx()));
    }
}

pub fn edge_fade(painter: &egui::Painter, rect: Rect, left: bool, right: bool, bg: Color32) {
    let w = 20.0_f32.min(rect.width() * 0.25);
    if w <= 1.0 {
        return;
    }
    let clear = Color32::TRANSPARENT;
    let add_quad = |r: Rect, c_left: Color32, c_right: Color32| {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(r.left_top(), c_left);
        mesh.colored_vertex(r.right_top(), c_right);
        mesh.colored_vertex(r.right_bottom(), c_right);
        mesh.colored_vertex(r.left_bottom(), c_left);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    };
    if left {
        add_quad(
            Rect::from_min_max(
                egui::pos2(rect.left() - 0.5, rect.top()),
                egui::pos2(rect.left(), rect.bottom()),
            ),
            bg,
            bg,
        );
        add_quad(
            Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + w, rect.bottom())),
            bg,
            clear,
        );
    }
    if right {
        add_quad(
            Rect::from_min_max(
                egui::pos2(rect.right() - w, rect.top()),
                rect.right_bottom(),
            ),
            clear,
            bg,
        );
        add_quad(
            Rect::from_min_max(
                rect.right_top(),
                egui::pos2(rect.right() + 0.5, rect.bottom()),
            ),
            bg,
            bg,
        );
    }
}
pub fn workspace_pill(ui: &mut Ui, index: usize, name: &str, selected: bool) -> Response {
    let p = palette(ui.ctx());
    let progress = ScalarTrack::sample(
        ui.ctx(),
        ui.id().with(("workspace", index)),
        f32::from(selected),
        DurationPreset::Smooth,
        Easing::EaseOutQuint,
    );
    let name_w = text::measure_line(ui.ctx(), name, TextRole::Body, true)
        .width_pt
        .ceil();
    let (r, res) = ui.allocate_exact_size(
        vec2(tokens::BUTTON + progress * (name_w + 10.), tokens::BUTTON),
        Sense::click(),
    );
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
    let paint = ui.painter_at(r);
    paint.rect_filled(
        r,
        tokens::BUTTON / 2.,
        mix(mix(p.surface0, p.surface1, hover), p.accent[0], progress),
    );
    let fg = mix(p.subtext, p.on_accent, progress);
    let num_w = tokens::BUTTON - 4. * progress;
    let mut number = r;
    number.set_width(num_w);
    ink(
        &paint,
        number,
        Align::Center,
        &(index + 1).to_string(),
        TextRole::Mono,
        selected,
        fg,
    );
    if progress > 0.01 {
        let mut label = r;
        label.min.x += num_w + 2.;
        ink(
            &paint,
            label,
            Align::Min,
            name,
            TextRole::Body,
            true,
            fg.gamma_multiply(progress),
        );
    }
    res
}
pub fn label(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Body, false, color)
}
pub fn strong(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Body, true, color)
}
pub fn heading(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Heading, true, color)
}
pub fn wrap_heading(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::wrap_label_role(ui, text_str, TextRole::Heading, true, color)
}
pub fn muted(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).overlay;
    text::label_role(ui, text_str, TextRole::Body, false, color)
}
pub fn small(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).subtext;
    text::label_role(ui, text_str, TextRole::Caption, false, color)
}
pub fn colored_label(ui: &mut Ui, color: Color32, text_str: impl AsRef<str>) -> Response {
    text::label_role(ui, text_str, TextRole::Body, false, color)
}
pub fn wrap_label(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::wrap_label_role(ui, text_str, TextRole::Body, false, color)
}
pub fn wrap_caption(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::wrap_label_role(ui, text_str, TextRole::Caption, false, color)
}
pub fn truncate_label(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::truncate_label_role(ui, text_str, TextRole::Body, false, color)
}
pub fn truncate_mono(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::truncate_label_role(ui, text_str, TextRole::Mono, false, color)
}
pub fn mono(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Mono, false, color)
}
pub fn caption(ui: &mut Ui, text_str: impl AsRef<str>, numeric: bool) -> Response {
    let role = if numeric {
        TextRole::MonoSmall
    } else {
        TextRole::Caption
    };
    let color = palette(ui.ctx()).subtext;
    text::label_role(ui, text_str, role, false, color)
}
pub fn confirm_buttons(ui: &mut Ui, cancel: &str, accept: &str, danger: bool) -> Option<bool> {
    ui.separator();
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), tokens::HEADER),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            let confirm = button(
                ui,
                accept,
                ButtonSpec::variant(if danger {
                    Variant::Danger
                } else {
                    Variant::Primary
                }),
            )
            .clicked();
            let dismissed = secondary(ui, cancel).clicked();
            if confirm {
                Some(true)
            } else if dismissed {
                Some(false)
            } else {
                None
            }
        },
    )
    .inner
}

#[cfg(test)]
mod tests;
