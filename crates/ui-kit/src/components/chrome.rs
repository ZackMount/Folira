use crate::{
    components::{
        Icon, Variant, icon, icon_button, icon_button_danger, icon_fitted_ink, icon_fitted_width,
        icon_on_baseline, icon_transformed, tooltip,
    },
    motion::{Presence, ScalarTrack, Spring},
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, CursorIcon, Layout, Rect, Response, Sense, StrokeKind, Ui, Vec2, vec2};

/// State-to-state icon button that morphs between `icon_off` and `icon_on` via a 0%->100% spring.
pub fn morph_icon_button(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    active: bool,
    icon_off: Icon,
    icon_on: Icon,
    label: &str,
    dot: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let (r, res) = ui.allocate_exact_size(Vec2::splat(tokens::BUTTON), Sense::click());
    let track_id = ui.id().with(id_salt);
    let hover = ScalarTrack::hover(
        &ctx,
        track_id.with("hover"),
        res.hovered() || res.has_focus(),
    );
    let press = ScalarTrack::hover(
        &ctx,
        track_id.with("press"),
        res.is_pointer_button_down_on(),
    );
    let morph = ScalarTrack::spring(
        &ctx,
        track_id.with("morph"),
        if active { 1. } else { 0. },
        Spring::Snappy,
    )
    .clamp(0., 1.);
    ui.painter().rect_filled(
        r,
        Radius::CONTROL,
        mix(p.surface0, p.surface1, press * 0.35).gamma_multiply(hover),
    );
    let fg = mix(p.subtext, p.text, hover);
    let box_rect = Rect::from_center_size(r.center(), Vec2::splat(tokens::ICON));
    if morph < 0.99 {
        let a = (1. - morph).clamp(0., 1.);
        icon_transformed(
            ui.painter(),
            box_rect,
            icon_off,
            fg.gamma_multiply(a),
            1. - 0.38 * morph,
            -0.55 * morph,
        );
    }
    if morph > 0.01 {
        let a = morph.clamp(0., 1.);
        icon_transformed(
            ui.painter(),
            box_rect,
            icon_on,
            fg.gamma_multiply(a),
            0.62 + 0.38 * morph,
            0.55 * (1. - morph),
        );
    }
    if dot {
        ui.painter()
            .circle_filled(r.right_top() + vec2(-4., 4.), 3., p.red);
    }
    tooltip(res, label)
}

/// Draw an icon that smoothly rotates between `0` and `target_angle_rad` via a 0%->100% spring.
pub fn rotated_icon_at(
    ui: &Ui,
    rect: Rect,
    id_salt: impl std::hash::Hash,
    active: bool,
    which: Icon,
    color: Color32,
    target_angle_rad: f32,
) {
    let angle = ScalarTrack::spring(
        ui.ctx(),
        ui.id().with(id_salt),
        if active { target_angle_rad } else { 0. },
        Spring::Snappy,
    );
    icon_transformed(ui.painter(), rect, which, color, 1., angle);
}

/// Configuration for a notification item (`elevated` floating toast or sleek drawer list row).
#[derive(Clone, Copy)]
pub struct NoticeCardSpec<'a> {
    pub icon: Icon,
    pub tone: Tone,
    pub message: &'a str,
    pub time: Option<&'a str>,
    pub action: Option<&'a str>,
    pub dismiss_tip: &'a str,
    pub elevated: bool,
    pub divider: bool,
}

/// Interaction outcome returned by [`notice_card`].
#[derive(Clone, Copy, Default)]
pub struct NoticeOutcome {
    pub dismissed: bool,
    pub action_clicked: bool,
}

/// Sleek macOS notification row (flat hairline list inside drawer, elevated card for live toasts).
pub fn notice_card(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    spec: NoticeCardSpec<'_>,
) -> NoticeOutcome {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let card_id = ui.id().with(id_salt);
    let shadow_slot = ui.painter().add(egui::Shape::Noop);
    let bg_slot = ui.painter().add(egui::Shape::Noop);
    let pad_x = if spec.elevated { 12_f32 } else { 8_f32 };
    let pad_y = if spec.elevated { 10_f32 } else { 9_f32 };
    let badge_side = 24_f32;
    let gap = Space::SM;
    let right_col = 40_f32;
    // Exact single-allocation geometry prevents Frame/horizontal spacing drift across rows,
    // locking every row's right-aligned timestamp to the exact same X column.
    let total_w = ui.available_width().max(140.);
    let text_w = (total_w - pad_x * 2. - badge_side - gap * 2. - right_col).max(60.);
    let text_m = text::measure_wrap(&ctx, spec.message, TextRole::Body, false, text_w);
    let text_h = text_m.height_pt.ceil();
    let action_h = if spec.action.is_some() { 24_f32 } else { 0_f32 };
    let body_h = text_h + action_h;
    let total_h = body_h.max(badge_side) + pad_y * 2.;
    let (rect, _) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    let hovered = ui.rect_contains_pointer(rect);
    let geom = NoticeGeom {
        card_id,
        rect,
        pad_x,
        badge_side,
        right_col,
        hovered,
    };
    paint_notice_chrome(ui, shadow_slot, bg_slot, geom, spec);
    let text_left = rect.left() + pad_x + badge_side + gap;
    let body_top = rect.center().y - body_h * 0.5;
    let text_rect = Rect::from_min_size(egui::pos2(text_left, body_top), vec2(text_w, text_h));
    text::paint_wrapped(
        &ui.painter_at(text_rect.expand(1.)),
        text_rect,
        Align::Min,
        spec.message,
        TextRole::Body,
        false,
        p.text,
    );
    let mut action_clicked = false;
    if let Some(label) = spec.action {
        let btn_w = (text::measure_line(&ctx, label, TextRole::Caption, true)
            .width_pt
            .ceil()
            + 16.)
            .min(text_w);
        let btn_rect = Rect::from_min_size(
            egui::pos2(text_left, text_rect.bottom() + 4.),
            vec2(btn_w, 20.),
        );
        let res = ui
            .interact(btn_rect, card_id.with("action"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let hot = ScalarTrack::hover(&ctx, card_id.with("action-hot"), res.hovered());
        let style = p.tone(spec.tone);
        let paint = ui.painter_at(btn_rect.expand(1.));
        paint.rect(
            btn_rect,
            Radius::CONTROL,
            mix(style.bg, style.border, hot * 0.35),
            (1_f32, style.border),
            StrokeKind::Inside,
        );
        text::paint_line(
            &paint,
            btn_rect,
            Align::Center,
            label,
            TextRole::Caption,
            true,
            style.fg,
        );
        action_clicked = res.clicked();
    }
    let dismissed = notice_trailing(ui, geom, spec);
    NoticeOutcome {
        dismissed,
        action_clicked,
    }
}

#[derive(Clone, Copy)]
struct NoticeGeom {
    card_id: egui::Id,
    rect: Rect,
    pad_x: f32,
    badge_side: f32,
    right_col: f32,
    hovered: bool,
}

fn paint_notice_chrome(
    ui: &Ui,
    shadow_slot: egui::layers::ShapeIdx,
    bg_slot: egui::layers::ShapeIdx,
    g: NoticeGeom,
    spec: NoticeCardSpec<'_>,
) {
    let ctx = ui.ctx();
    let p = palette(ctx);
    let hot = ScalarTrack::hover(ctx, g.card_id.with("hot"), g.hovered);
    if spec.elevated {
        ui.painter().set(
            shadow_slot,
            ui.visuals().window_shadow.as_shape(g.rect, Radius::CARD),
        );
        ui.painter().set(
            bg_slot,
            egui::epaint::RectShape::new(
                g.rect,
                Radius::CARD,
                p.base,
                egui::Stroke::new(1_f32, p.surface1),
                StrokeKind::Inside,
            ),
        );
    } else {
        if hot > 0.01 {
            ui.painter().set(
                bg_slot,
                egui::epaint::RectShape::filled(
                    g.rect,
                    Radius::CONTROL,
                    p.surface0.gamma_multiply(hot * 0.55),
                ),
            );
        }
        if spec.divider {
            ui.painter().line_segment(
                [
                    egui::pos2(
                        g.rect.left() + g.pad_x + g.badge_side + Space::SM,
                        g.rect.bottom(),
                    ),
                    egui::pos2(g.rect.right() - g.pad_x, g.rect.bottom()),
                ],
                (1_f32, p.surface0.gamma_multiply(0.55)),
            );
        }
    }
    let tone_style = p.tone(spec.tone);
    let badge_rect = Rect::from_center_size(
        egui::pos2(
            g.rect.left() + g.pad_x + g.badge_side * 0.5,
            g.rect.center().y,
        ),
        Vec2::splat(g.badge_side),
    );
    ui.painter().rect_filled(badge_rect, 6., tone_style.bg);
    icon(
        ui.painter(),
        Rect::from_center_size(badge_rect.center(), Vec2::splat(13.)),
        spec.icon,
        tone_style.fg,
    );
}

fn notice_trailing(ui: &mut Ui, g: NoticeGeom, spec: NoticeCardSpec<'_>) -> bool {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let (show_btn, btn_opacity) = if spec.elevated {
        (true, 1.)
    } else {
        let rev = Presence::hover_reveal(&ctx, g.card_id.with("del"), g.hovered);
        (rev.alive, rev.opacity)
    };
    if let Some(stamp) = spec.time {
        let time_alpha = (1. - btn_opacity).clamp(0., 1.);
        if time_alpha > 0.02 {
            let time_rect = Rect::from_min_max(
                egui::pos2(g.rect.right() - g.pad_x - g.right_col, g.rect.top()),
                egui::pos2(g.rect.right() - g.pad_x, g.rect.bottom()),
            );
            text::paint_line(
                ui.painter(),
                time_rect,
                Align::Max,
                stamp,
                TextRole::MonoSmall,
                false,
                p.overlay.gamma_multiply(time_alpha),
            );
        }
    }
    if !show_btn {
        return false;
    }
    let btn_rect = Rect::from_center_size(
        egui::pos2(
            g.rect.right() - g.pad_x - tokens::BUTTON * 0.5,
            g.rect.center().y,
        ),
        Vec2::splat(tokens::BUTTON),
    );
    let mut btn_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(g.card_id.with("btn"))
            .max_rect(btn_rect)
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    btn_ui.multiply_opacity(btn_opacity);
    if spec.elevated {
        icon_button(&mut btn_ui, Icon::Close, spec.dismiss_tip, false).clicked()
    } else {
        icon_button_danger(&mut btn_ui, Icon::Close, spec.dismiss_tip).clicked()
    }
}

/// Refined compact macOS tag chip used for Smart Filters (6px radius, crisp 1px border).
pub fn filter_chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let text_w = text::measure_line(&ctx, label, TextRole::Caption, selected)
        .width_pt
        .ceil();
    let w = (text_w + 18.).min(ui.max_rect().width().max(32.));
    let (r, res) = ui.allocate_exact_size(vec2(w, 24.), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(&ctx, res.id.with("hot"), res.hovered());
    let active = ScalarTrack::spring(
        &ctx,
        res.id.with("sel"),
        if selected { 1. } else { 0. },
        Spring::Snappy,
    )
    .clamp(0., 1.);
    let accent_style = p.tone(Tone::Accent);
    let idle_bg = mix(p.mantle, p.surface0, hover * 0.85);
    let bg = mix(idle_bg, accent_style.bg, active);
    let edge = mix(
        mix(p.surface0, p.surface1, hover),
        accent_style.border,
        active,
    );
    let fg = mix(mix(p.subtext, p.text, hover), accent_style.fg, active);
    let paint = ui.painter_at(r.expand(1.));
    paint.rect(
        r.shrink(0.5),
        Radius::CONTROL,
        bg,
        (1., edge),
        StrokeKind::Inside,
    );
    let inner = r.shrink2(vec2(6., 0.));
    if text_w > inner.width() {
        let clipped = paint.with_clip_rect(inner.intersect(paint.clip_rect()));
        text::paint_truncated(
            &clipped,
            inner,
            Align::Min,
            label,
            TextRole::Caption,
            selected,
            fg,
        );
        tooltip(res, label)
    } else {
        text::paint_line(
            &paint,
            r,
            Align::Center,
            label,
            TextRole::Caption,
            selected,
            fg,
        );
        res
    }
}

/// Balanced fixed-width action button with centered SF Symbol + label for Inspector grids.
pub fn action_button_fill(
    ui: &mut Ui,
    which: Icon,
    label: &str,
    variant: Variant,
    width: f32,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let (r, res) = ui.allocate_exact_size(vec2(width.max(48.), 28.), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(&ctx, res.id.with("hot"), res.hovered());
    let press = ScalarTrack::hover(&ctx, res.id.with("press"), res.is_pointer_button_down_on());
    let danger = p.tone(Tone::Danger);
    let (bg, hot, edge, fg) = match variant {
        Variant::Primary => (
            p.accent[0],
            mix(p.accent[0], p.text, 0.12),
            p.accent[0],
            p.on_accent,
        ),
        Variant::Secondary => (
            mix(p.mantle, p.surface0, 0.65),
            p.surface0,
            mix(p.surface0, p.surface1, 0.65 + hover * 0.35),
            p.text,
        ),
        Variant::Ghost => (
            Color32::TRANSPARENT,
            p.surface0,
            Color32::TRANSPARENT,
            p.subtext,
        ),
        Variant::Danger => (
            danger.bg,
            mix(danger.bg, p.red, 0.14),
            danger.border,
            danger.fg,
        ),
    };
    let fill = mix(mix(bg, hot, hover), p.surface1, press * 0.18);
    let paint = ui.painter_at(r.expand(1.));
    paint.rect(
        r.shrink(0.5),
        Radius::CONTROL,
        fill,
        (1., edge),
        StrokeKind::Inside,
    );
    let strong = variant == Variant::Primary;
    let label_w = text::measure_line(&ctx, label, TextRole::Caption, strong)
        .width_pt
        .ceil();
    let icon_w = 13.;
    let gap = 5.;
    let pad_x = 8.;
    let avail_label = (r.width() - pad_x * 2. - icon_w - gap).max(8.);
    let truncated = label_w > avail_label;
    let start_x = if truncated {
        r.left() + pad_x
    } else {
        r.center().x - (icon_w + gap + label_w) * 0.5
    };
    let icon_rect = Rect::from_center_size(
        egui::pos2(start_x + icon_w * 0.5, r.center().y),
        Vec2::splat(icon_w),
    );
    icon(&paint, icon_rect, which, fg);
    let text_rect = Rect::from_min_max(
        egui::pos2(start_x + icon_w + gap, r.top()),
        egui::pos2(
            (r.right() - pad_x).max(start_x + icon_w + gap + 1.),
            r.bottom(),
        ),
    );
    let clipped = paint.with_clip_rect(text_rect.intersect(paint.clip_rect()));
    if truncated {
        text::paint_truncated(
            &clipped,
            text_rect,
            Align::Min,
            label,
            TextRole::Caption,
            strong,
            fg,
        );
        tooltip(res, label)
    } else {
        text::paint_line(
            &clipped,
            text_rect,
            Align::Min,
            label,
            TextRole::Caption,
            strong,
            fg,
        );
        res
    }
}

/// Finder-style interactive folder breadcrumb bar with uniform segment clamping when long.
fn breadcrumb_widths(natural: &[f32], avail: f32, total_chevrons: f32) -> Vec<f32> {
    let count = natural.len();
    let natural_sum: f32 = natural.iter().sum::<f32>() + total_chevrons;
    if natural_sum <= avail {
        return natural.to_vec();
    }
    // Finder-style water-filling uniform cap: short segments keep their natural width while
    // every overflowing folder shares the exact same uniform width and tail-truncates with `…`.
    let min_seg = 38_f32;
    let budget = (avail - total_chevrons).max(min_seg * count as f32);
    let mut sorted = natural.to_vec();
    sorted.sort_by(f32::total_cmp);
    let mut remaining = budget;
    let mut cap = (budget / count as f32).max(min_seg);
    for (i, &w) in sorted.iter().enumerate() {
        let left = (count - i) as f32;
        let share = remaining / left;
        if w <= share {
            remaining -= w;
        } else {
            cap = share.max(min_seg);
            break;
        }
    }
    natural.iter().map(|&w| w.min(cap)).collect()
}

/// Keyboard focus state passed into [`path_breadcrumbs_focused`].
#[derive(Clone, Copy, Default)]
pub struct BreadcrumbFocus {
    pub focused: Option<usize>,
    pub activate: bool,
}

pub fn path_breadcrumbs(
    ui: &mut Ui,
    segments: &[(&str, bool)],
    max_width: f32,
    click_tip: &str,
) -> Option<usize> {
    path_breadcrumbs_focused(
        ui,
        segments,
        max_width,
        click_tip,
        BreadcrumbFocus::default(),
    )
}

#[derive(Clone, Copy)]
struct BreadcrumbMetrics {
    cap_h: f32,
    x_h: f32,
    drive_h: f32,
    folder_h: f32,
    file_h: f32,
    chev_h: f32,
    chevron_w: f32,
    pad_x: f32,
    icon_gap: f32,
    bar_h: f32,
}

impl BreadcrumbMetrics {
    fn for_ctx(ctx: &egui::Context) -> Self {
        let font_pt = TextRole::Caption.id(ctx).size;
        let fm = text::role_metrics(ctx, TextRole::Caption, false);
        let cap_h = fm.cap_height.max(7.0);
        let x_h = fm.x_height.max(cap_h * 0.7);
        // Scale every breadcrumb SF Symbol directly from CoreText `cap_height` and anchor its flat
        // base onto the shared text baseline (matching native macOS Finder `NSPathControl`).
        let chev_h = (cap_h * 0.78).clamp(6., 11.5);
        let chev_ink_w = icon_fitted_width(ctx, chev_h, Icon::ChevronRight);
        Self {
            cap_h,
            x_h,
            drive_h: (cap_h * 1.05).clamp(8., 15.),
            folder_h: (cap_h * 1.14).clamp(8.5, 16.),
            file_h: (cap_h * 1.18).clamp(9., 16.5),
            chev_h,
            chevron_w: (chev_ink_w + 6.).clamp(10., 16.),
            pad_x: 4.0,
            icon_gap: 4.5,
            bar_h: (font_pt + 7.5).clamp(19., 23.5),
        }
    }

    fn baseline_y(self, center_y: f32, scale: f32) -> f32 {
        let mid_above_base = f32::midpoint(self.cap_h, self.x_h) * 0.5;
        ((center_y + mid_above_base) * scale).round() / scale
    }

    fn icon_for(self, idx: usize, is_dir: bool) -> (Icon, f32, f32) {
        if idx == 0 {
            (Icon::HardDrive, self.drive_h, 0.0)
        } else if is_dir {
            (Icon::Folder, self.folder_h, 0.0)
        } else {
            (Icon::File, self.file_h, 0.5)
        }
    }
}

#[derive(Clone, Copy)]
struct CrumbSegment<'a> {
    idx: usize,
    label: &'a str,
    is_dir: bool,
    is_last: bool,
    width: f32,
    icon_w: f32,
    focus: BreadcrumbFocus,
    click_tip: &'a str,
}

fn draw_breadcrumb_segment(
    ui: &mut Ui,
    m: BreadcrumbMetrics,
    scale: f32,
    seg: CrumbSegment<'_>,
) -> bool {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let (r, res) = ui.allocate_exact_size(vec2(seg.width, m.bar_h), Sense::click());
    let baseline_y = m.baseline_y(r.center().y, scale);
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let focused = seg.focus.focused == Some(seg.idx);
    let kb_hot = focused && super::keyboard_focus_visible(&ctx);
    let hover = ScalarTrack::hover(
        &ctx,
        res.id.with(("crumb", seg.idx)),
        res.hovered() || kb_hot,
    );
    let paint = ui.painter_at(r);
    if hover > 0.01 {
        paint.rect_filled(r, 4., p.surface0.gamma_multiply(hover * 0.85));
    }
    let (glyph, target_h, bottom_off) = m.icon_for(seg.idx, seg.is_dir);
    icon_on_baseline(
        &paint,
        r.left() + m.pad_x + seg.icon_w * 0.5,
        baseline_y,
        target_h,
        bottom_off,
        glyph,
        mix(
            if seg.is_dir { p.blue } else { p.subtext },
            p.accent[0],
            hover * 0.7,
        ),
    );
    let text_left = r.left() + m.pad_x + seg.icon_w + m.icon_gap;
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, r.top()),
        egui::pos2((r.right() - m.pad_x).max(text_left + 1.), r.bottom()),
    );
    text::paint_on_baseline(
        &paint,
        text_rect,
        Align::Min,
        seg.label,
        text::BaselineSpec {
            baseline_y,
            role: TextRole::Caption,
            strong: seg.is_last,
            color: mix(if seg.is_last { p.text } else { p.subtext }, p.text, hover),
            truncate: true,
        },
    );
    super::paint_focus_ring_if(ui, r, 4., focused);
    let tip = if seg.click_tip.is_empty() {
        seg.label.to_owned()
    } else {
        format!("{}\n{}", seg.label, seg.click_tip)
    };
    tooltip(res, tip).clicked() || (focused && seg.focus.activate)
}

pub fn path_breadcrumbs_focused(
    ui: &mut Ui,
    segments: &[(&str, bool)],
    max_width: f32,
    click_tip: &str,
    focus: BreadcrumbFocus,
) -> Option<usize> {
    if segments.is_empty() {
        return None;
    }
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let m = BreadcrumbMetrics::for_ctx(&ctx);
    let scale = ctx.pixels_per_point().max(1.);
    let count = segments.len();
    let total_chevrons = m.chevron_w * count.saturating_sub(1) as f32;
    let avail = max_width.min(ui.available_width()).max(80.);
    let icon_widths: Vec<f32> = segments
        .iter()
        .enumerate()
        .map(|(idx, &(_, is_dir))| {
            let (glyph, target_h, _) = m.icon_for(idx, is_dir);
            icon_fitted_width(&ctx, target_h, glyph)
        })
        .collect();
    let natural: Vec<f32> = segments
        .iter()
        .enumerate()
        .map(|(idx, &(label, _))| {
            let is_last = idx + 1 == count;
            text::measure_line(&ctx, label, TextRole::Caption, is_last)
                .width_pt
                .ceil()
                + icon_widths[idx]
                + m.icon_gap
                + m.pad_x * 2.
        })
        .collect();
    let widths = breadcrumb_widths(&natural, avail, total_chevrons);
    let mut clicked = None;
    let prev_spacing = ui.spacing().item_spacing.x;
    ui.spacing_mut().item_spacing.x = 0.;
    for (idx, &(label, is_dir)) in segments.iter().enumerate() {
        if idx > 0 {
            let (chev_rect, _) = ui.allocate_exact_size(vec2(m.chevron_w, m.bar_h), Sense::hover());
            let baseline_y = m.baseline_y(chev_rect.center().y, scale);
            icon_fitted_ink(
                ui.painter(),
                egui::pos2(chev_rect.center().x, baseline_y - m.cap_h * 0.5),
                m.chev_h,
                Icon::ChevronRight,
                p.overlay,
            );
        }
        if draw_breadcrumb_segment(
            ui,
            m,
            scale,
            CrumbSegment {
                idx,
                label,
                is_dir,
                is_last: idx + 1 == count,
                width: widths[idx],
                icon_w: icon_widths[idx],
                focus,
                click_tip,
            },
        ) {
            clicked = Some(idx);
        }
    }
    ui.spacing_mut().item_spacing.x = prev_spacing;
    clicked
}

/// Compact interactive chip for the bottom status bar.
pub fn status_chip(
    ui: &mut Ui,
    dot: Option<Tone>,
    label: &str,
    tone: Tone,
    monospace: bool,
) -> Response {
    let p = palette(ui.ctx());
    let role = if monospace {
        TextRole::MonoSmall
    } else {
        TextRole::Caption
    };
    let text_w = text::measure_line(ui.ctx(), label, role, false)
        .width_pt
        .ceil();
    let dot_w = if dot.is_some() { 11. } else { 0. };
    let w = (text_w + dot_w + 16.).min(ui.available_width().max(32.));
    let (r, res) = ui.allocate_exact_size(vec2(w, 18.), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hot"), res.hovered());
    let paint = ui.painter_at(r);
    let (bg, edge, fg) = if tone == Tone::Neutral {
        (
            p.surface0.gamma_multiply(hover * 0.85),
            Color32::TRANSPARENT,
            mix(p.subtext, p.text, hover),
        )
    } else {
        let style = p.tone(tone);
        (
            mix(style.bg, style.border, hover * 0.28),
            mix(style.border, style.fg, hover * 0.25),
            style.fg,
        )
    };
    paint.rect(r, r.height() / 2., bg, (1., edge), StrokeKind::Inside);
    if let Some(dot_tone) = dot {
        paint.circle_filled(
            egui::pos2(r.left() + 10., r.center().y),
            3.,
            p.tone(dot_tone).fg,
        );
    }
    let text_rect = Rect::from_min_max(
        egui::pos2(r.left() + 8. + dot_w, r.top()),
        egui::pos2((r.right() - 8.).max(r.left() + 9. + dot_w), r.bottom()),
    );
    text::paint_line(&paint, text_rect, Align::Min, label, role, false, fg);
    res
}

/// Monospace trailing size/metric label locked to the exact same baseline as [`path_breadcrumbs`].
pub fn status_trailing_mono(ui: &mut Ui, label: impl AsRef<str>) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let m = BreadcrumbMetrics::for_ctx(&ctx);
    let scale = ctx.pixels_per_point().max(1.);
    let text_str = label.as_ref();
    let w = text::measure_line(&ctx, text_str, TextRole::MonoSmall, false)
        .width_pt
        .ceil()
        .max(1.0);
    let (r, res) = ui.allocate_exact_size(vec2(w, m.bar_h), Sense::hover());
    let baseline_y = m.baseline_y(r.center().y, scale);
    text::paint_on_baseline(
        &ui.painter_at(r),
        r,
        Align::Min,
        text_str,
        text::BaselineSpec {
            baseline_y,
            role: TextRole::MonoSmall,
            strong: false,
            color: p.subtext,
            truncate: false,
        },
    );
    res
}

/// Clickable truncated path button for the bottom status bar (click to copy).
pub fn status_path_button(ui: &mut Ui, kind: Icon, path_text: &str, max_width: f32) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let m = BreadcrumbMetrics::for_ctx(&ctx);
    let scale = ctx.pixels_per_point().max(1.);
    let (icon_h, bottom_off) = if kind == Icon::File {
        (m.file_h, 0.5)
    } else {
        (m.folder_h, 0.0)
    };
    let icon_w = icon_fitted_width(&ctx, icon_h, kind);
    let pad_left = 5.0_f32;
    let icon_gap = 4.5_f32;
    let pad_right = 6.0_f32;
    let text_w = text::measure_line(&ctx, path_text, TextRole::MonoSmall, false)
        .width_pt
        .ceil();
    let w = (text_w + pad_left + icon_w + icon_gap + pad_right)
        .min(max_width.max(60.))
        .min(ui.available_width().max(60.));
    let (r, res) = ui.allocate_exact_size(vec2(w, m.bar_h), Sense::click());
    let baseline_y = m.baseline_y(r.center().y, scale);
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(&ctx, res.id.with("hot"), res.hovered());
    let paint = ui.painter_at(r);
    if hover > 0.01 {
        paint.rect_filled(r, r.height() / 2., p.surface0.gamma_multiply(hover * 0.85));
    }
    icon_on_baseline(
        &paint,
        r.left() + pad_left + icon_w * 0.5,
        baseline_y,
        icon_h,
        bottom_off,
        kind,
        mix(p.subtext, p.accent[0], hover * 0.7),
    );
    let text_left = r.left() + pad_left + icon_w + icon_gap;
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, r.top()),
        egui::pos2((r.right() - pad_right).max(text_left + 1.), r.bottom()),
    );
    let clipped = paint.with_clip_rect(text_rect.intersect(paint.clip_rect()));
    text::paint_on_baseline(
        &clipped,
        text_rect,
        Align::Min,
        path_text,
        text::BaselineSpec {
            baseline_y,
            role: TextRole::MonoSmall,
            strong: false,
            color: mix(p.subtext, p.text, hover),
            truncate: text_w > text_rect.width(),
        },
    );
    res
}

/// Draggable macOS application card used in the floating Full Disk Access guide.
pub fn drag_app_card(
    ui: &mut Ui,
    icon_tex: Option<&egui::TextureHandle>,
    title: &str,
    subtitle: &str,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let bg_slot = ui.painter().add(egui::Shape::Noop);
    let frame = egui::Frame::new()
        .corner_radius(Radius::CARD)
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = Space::MD;
                let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(48.), Sense::hover());
                if let Some(tex) = icon_tex {
                    ui.painter().image(
                        tex.id(),
                        icon_rect,
                        Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                        Color32::WHITE,
                    );
                } else {
                    icon(
                        ui.painter(),
                        icon_rect.shrink(6.),
                        Icon::Shield,
                        p.accent[0],
                    );
                }
                let text_w = (ui.available_width() - 22.).max(120.);
                ui.allocate_ui_with_layout(vec2(text_w, 48.), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(text_w);
                    ui.add_space(2.);
                    text::label_role(ui, title, TextRole::Heading, true, p.text);
                    ui.add_space(2.);
                    text::wrap_label_role(ui, subtitle, TextRole::Caption, false, p.subtext);
                });
                let (grip_rect, _) = ui.allocate_exact_size(vec2(16., 48.), Sense::hover());
                icon(
                    ui.painter(),
                    Rect::from_center_size(grip_rect.center(), Vec2::splat(14.)),
                    Icon::Detach,
                    p.overlay,
                );
            });
        });
    let rect = frame.response.rect;
    let id = ui.id().with(("drag-app-card", title));
    let pressing = ui.input(|i| i.pointer.primary_down()) && ui.rect_contains_pointer(rect);
    let res = ui
        .interact(rect, id, Sense::click_and_drag())
        .on_hover_cursor(if pressing {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        });
    let hot = ScalarTrack::hover(&ctx, id.with("hot"), res.hovered() || res.dragged());
    let bg = mix(p.mantle, p.surface0, hot * 0.45);
    let edge = mix(p.surface1, p.accent[0], 0.35 + hot * 0.65);
    ui.painter().set(
        bg_slot,
        egui::epaint::RectShape::new(
            rect,
            Radius::CARD,
            bg,
            egui::Stroke::new(1. + 0.5 * hot, edge),
            StrokeKind::Inside,
        ),
    );
    res
}

/// Sleek native macOS inline status indicator: glowing semantic dot + crisp label (no heavy pill).
pub fn status_indicator(ui: &mut Ui, tone: Tone, label: &str) {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let dot_color = match tone {
        Tone::Success => p.green,
        Tone::Warning => p.peach,
        Tone::Danger => p.red,
        Tone::Info => p.blue,
        Tone::Accent => p.accent[0],
        Tone::Neutral => p.overlay,
    };
    let text_w = text::measure_line(&ctx, label, TextRole::Caption, true)
        .width_pt
        .ceil();
    let total_w = (22. + text_w).min(ui.available_width().max(40.));
    let (r, _) = ui.allocate_exact_size(vec2(total_w, 28.), Sense::hover());
    let paint = ui.painter();
    let dot_center = egui::pos2(r.left() + 8., r.center().y);
    paint.circle_filled(dot_center, 7., dot_color.gamma_multiply(0.18));
    paint.circle_filled(dot_center, 3.6, dot_color);
    let text_rect = Rect::from_min_max(egui::pos2(r.left() + 20., r.top()), r.right_bottom());
    text::paint_truncated(
        &ui.painter_at(text_rect.expand(1.)),
        text_rect,
        Align::Min,
        label,
        TextRole::Caption,
        true,
        p.subtext,
    );
}
