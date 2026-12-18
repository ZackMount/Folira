use super::{Icon, icon, ink, tooltip};
use crate::{
    motion::ScalarTrack,
    text,
    tokens::{self, Radius, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

const TEXT_INSET: f32 = 10.;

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
    fn label_role(self) -> TextRole {
        if self.monospace {
            TextRole::Mono
        } else {
            TextRole::Body
        }
    }

    #[must_use]
    pub fn height(self, ctx: &egui::Context) -> f32 {
        let line =
            text::line_height(ctx, self.label_role(), self.variant == Variant::Primary).ceil();
        match self.size {
            Size::Sm => (line + 6.).max(24.),
            Size::Md => (line + 10.).max(28.),
        }
    }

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
    let role = spec.label_role();
    let strong = spec.variant == Variant::Primary;
    let height = spec.height(ui.ctx());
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
    let width = (2. * TEXT_INSET + lead + text_w.ceil() + hint_w.ceil()).min(ui.max_rect().width());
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
    let mut paint = ui.painter().clone();
    if !spec.enabled {
        paint.multiply_opacity(0.5);
    }
    paint.rect_filled(
        r,
        Radius::CONTROL,
        mix(mix(bg, hot, hover), p.surface2, press * 0.25),
    );
    paint_button_lead(&paint, r, spec, p, fg);
    let mut content = r.shrink2(vec2(TEXT_INSET, 0.));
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

/// Dropdown trigger button with left-aligned value text and a spring-rotated trailing chevron.
pub fn select_button(ui: &mut Ui, label: impl AsRef<str>, open: bool, min_width: f32) -> Response {
    select_trigger(
        ui,
        label.as_ref(),
        None,
        open,
        min_width,
        ui.available_width().max(60.),
    )
}

pub fn option_button(ui: &mut Ui, which: Icon, label: &str, active: bool, limit: f32) -> Response {
    let min = 76.;
    let max = limit.max(tokens::BUTTON);
    let target = (text::measure_line(ui.ctx(), label, TextRole::Body, false)
        .width_pt
        .ceil()
        + 58.)
        .max(min)
        .min(max);
    let id = ui.next_auto_id().with("option-width");
    let stable = ui.ctx().data_mut(|d| {
        let last = d.get_temp::<f32>(id.with("limit"));
        d.insert_temp(id.with("limit"), max);
        last.is_some_and(|w| (w - max).abs() < 0.5)
    });
    let width = ScalarTrack::spring_tracked_if(
        ui.ctx(),
        id,
        target,
        target,
        crate::motion::Spring::Layout,
        stable && tokens::look(ui.ctx()).motion.pages.page_transitions,
    )
    .0
    .clamp(tokens::BUTTON, max);
    select_trigger(ui, label, Some((which, active)), false, width, width)
}

fn select_trigger(
    ui: &mut Ui,
    label_str: &str,
    leading: Option<(Icon, bool)>,
    open: bool,
    min_width: f32,
    max_width: f32,
) -> Response {
    let p = palette(ui.ctx());
    let enabled = ui.is_enabled();
    let text_h = text::line_height(ui.ctx(), TextRole::Body, false).ceil();
    let height = (text_h + 10.).max(tokens::BUTTON);
    let text_w = text::measure_line(ui.ctx(), label_str, TextRole::Body, false).width_pt;
    let lead = if leading.is_some() { 20. } else { 0. };
    let width = (text_w.ceil() + 38. + lead).max(min_width).min(max_width);
    let (r, res) = ui.allocate_exact_size(
        vec2(width, height),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let res = if enabled {
        res.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        res
    };
    let open = open || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&res));
    let hover = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("hover"),
        enabled && (res.hovered() || res.has_focus() || open),
    );
    let press = ScalarTrack::hover(
        ui.ctx(),
        res.id.with("press"),
        enabled && res.is_pointer_button_down_on(),
    );
    let mut paint = ui.painter().clone();
    if !enabled {
        paint.multiply_opacity(0.5);
    }
    let bg = mix(mix(p.surface0, p.surface1, hover), p.surface2, press * 0.25);
    let edge = if open {
        p.accent[0]
    } else {
        mix(p.surface1, p.surface2, hover)
    };
    paint.rect(r, Radius::CONTROL, bg, (1., edge), egui::StrokeKind::Inside);
    if let Some((which, active)) = leading {
        let compact = width < 76.;
        let center = if compact {
            r.center()
        } else {
            r.left_center() + vec2(15., 0.)
        };
        icon(
            &paint,
            Rect::from_center_size(center, Vec2::splat(tokens::ICON)),
            which,
            if active { p.accent[0] } else { p.subtext },
        );
        if compact {
            return tooltip(res, label_str);
        }
    }
    let chevron = Rect::from_center_size(r.right_center() - vec2(14., 0.), Vec2::splat(14.));
    super::rotated_icon_on(
        &paint,
        res.id.with("chevron"),
        chevron,
        open,
        Icon::ChevronDown,
        mix(p.subtext, p.text, hover),
        std::f32::consts::PI,
    );
    let content = Rect::from_min_max(
        pos2(r.left() + 10. + lead, r.top()),
        pos2((r.right() - 26.).max(r.left() + 12.), r.bottom()),
    );
    let clipped = paint.with_clip_rect(content.intersect(paint.clip_rect()));
    if text_w > content.width() {
        text::paint_truncated(
            &clipped,
            content,
            Align::Min,
            label_str,
            TextRole::Body,
            false,
            p.text,
        );
        tooltip(res, label_str)
    } else {
        ink(
            &clipped,
            content,
            Align::Min,
            label_str,
            TextRole::Body,
            false,
            p.text,
        );
        res
    }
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
    let row_h = (text::line_height(ui.ctx(), TextRole::Body, spec.checked == Some(true)).ceil()
        + 8.)
        .max(28.);
    let (r, res) = ui.allocate_exact_size(vec2(width, row_h), sense);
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
        right_x = paint_menu_shortcut(ui, r, left_x, right_x, shortcut, spec.enabled, p);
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

fn paint_menu_shortcut(
    ui: &Ui,
    row: Rect,
    left_x: f32,
    right_x: f32,
    shortcut: &str,
    enabled: bool,
    p: tokens::Palette,
) -> f32 {
    let sc_w = text::measure_line(ui.ctx(), shortcut, TextRole::MonoSmall, false)
        .width_pt
        .ceil();
    let sc_rect = Rect::from_min_max(pos2(right_x - sc_w, row.top()), pos2(right_x, row.bottom()));
    let sc_m = text::role_metrics(ui.ctx(), TextRole::MonoSmall, false);
    text::paint_on_baseline(
        ui.painter(),
        sc_rect,
        Align::Max,
        shortcut,
        text::BaselineSpec {
            baseline_y: row.center().y + sc_m.cap_height * 0.5,
            role: TextRole::MonoSmall,
            strong: false,
            color: if enabled { p.overlay } else { p.dim },
            truncate: false,
        },
    );
    (sc_rect.left() - 12.).max(left_x + 1.)
}

/// Compact 9 pt hairline divider for context menus (avoids egui's wide default separator gap).
pub fn menu_divider(ui: &mut Ui) {
    let p = palette(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().max(1.), 9.), Sense::hover());
    let y = r.center().y.round();
    ui.painter().line_segment(
        [pos2(r.left() + 8., y), pos2(r.right() - 8., y)],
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
    let mut paint = ui.painter().clone();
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

pub fn confirm_buttons(ui: &mut Ui, cancel: &str, accept: &str, danger: bool) -> Option<bool> {
    ui.separator();
    let row_h = (text::line_height(ui.ctx(), TextRole::Body, true).ceil() + 10.)
        .max(tokens::header_height(ui.ctx()));
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), row_h),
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
