use crate::{
    components::{
        Icon, icon_fitted_ink, icon_fitted_width, icon_on_baseline, paint_entry_icon, tooltip,
    },
    motion::ScalarTrack,
    text,
    tokens::{FileIconStyle, TextRole, Tone, look, mix, palette},
};
use egui::{Align, Color32, CursorIcon, Rect, Response, Sense, StrokeKind, Ui, vec2};
use std::path::{Path, PathBuf};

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
        let fm = text::role_metrics(ctx, TextRole::Caption, false);
        let cap_h = fm.cap_height.max(7.0);
        let x_h = fm.x_height.max(cap_h * 0.7);
        // Scale every breadcrumb SF Symbol directly from CoreText `cap_height` and anchor its flat
        // base onto the shared text baseline (matching native macOS Finder `NSPathControl`).
        let chev_h = (cap_h * 0.78).clamp(6., 12.5);
        let chev_ink_w = icon_fitted_width(ctx, chev_h, Icon::ChevronRight);
        Self {
            cap_h,
            x_h,
            drive_h: (cap_h * 1.05).clamp(8., 16.),
            folder_h: (cap_h * 1.14).clamp(8.5, 17.),
            file_h: (cap_h * 1.18).clamp(9., 17.5),
            chev_h,
            chevron_w: (chev_ink_w + 6.).clamp(10., 18.),
            pad_x: 4.0,
            icon_gap: 4.5,
            bar_h: (fm.line_height.ceil() + 5.).max(19.),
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
    path: &'a Path,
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
    let paint = ui.painter();
    if hover > 0.01 {
        paint.rect_filled(r, 4., p.surface0.gamma_multiply(hover * 0.85));
    }
    if look(&ctx).file_icons == FileIconStyle::System {
        let side = (m.bar_h - 4.).clamp(12., 16.);
        let icon_rect = Rect::from_center_size(
            egui::pos2(r.left() + m.pad_x + seg.icon_w * 0.5, r.center().y),
            egui::Vec2::splat(side),
        );
        paint_entry_icon(paint, icon_rect, seg.path, seg.is_dir, false);
    } else {
        let (glyph, target_h, bottom_off) = m.icon_for(seg.idx, seg.is_dir);
        icon_on_baseline(
            paint,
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
    }
    let text_left = r.left() + m.pad_x + seg.icon_w + m.icon_gap;
    let text_rect = Rect::from_min_max(
        egui::pos2(text_left, r.top()),
        egui::pos2((r.right() - m.pad_x).max(text_left + 1.), r.bottom()),
    );
    text::paint_on_baseline(
        paint,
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
    let native_icons = look(&ctx).file_icons == FileIconStyle::System;
    let native_side = (m.bar_h - 4.).clamp(12., 16.);
    let icon_widths: Vec<f32> = segments
        .iter()
        .enumerate()
        .map(|(idx, &(_, is_dir))| {
            if native_icons {
                native_side
            } else {
                let (glyph, target_h, _) = m.icon_for(idx, is_dir);
                icon_fitted_width(&ctx, target_h, glyph)
            }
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
    let mut accum = PathBuf::new();
    for (idx, &(label, is_dir)) in segments.iter().enumerate() {
        if idx == 0 && label == "/" {
            accum.push("/");
        } else {
            accum.push(label);
        }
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
                path: &accum,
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
    let measured = text::measure_line(ui.ctx(), label, role, false);
    let text_w = measured.width_pt.ceil();
    let dot_w = if dot.is_some() { 11. } else { 0. };
    let chip_w = (text_w + dot_w + 16.).min(ui.available_width().max(32.));
    let chip_h = (measured.height_pt.ceil() + 4.).max(18.);
    let (r, res) = ui.allocate_exact_size(vec2(chip_w, chip_h), Sense::click());
    let res = res.on_hover_cursor(CursorIcon::PointingHand);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hot"), res.hovered());
    let paint = ui.painter();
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
    if text_w > text_rect.width() {
        let clipped = paint.with_clip_rect(text_rect.intersect(paint.clip_rect()));
        text::paint_truncated(&clipped, text_rect, Align::Min, label, role, false, fg);
    } else {
        text::paint_line(paint, text_rect, Align::Min, label, role, false, fg);
    }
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
        ui.painter(),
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
    let paint = ui.painter();
    if hover > 0.01 {
        paint.rect_filled(r, r.height() / 2., p.surface0.gamma_multiply(hover * 0.85));
    }
    icon_on_baseline(
        paint,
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
    let m = text::measure_line(&ctx, label, TextRole::Caption, true);
    let text_w = m.width_pt.ceil();
    let total_w = (22. + text_w).min(ui.available_width().max(40.));
    let row_h = (m.height_pt.ceil() + 8.).max(28.);
    let (r, _) = ui.allocate_exact_size(vec2(total_w, row_h), Sense::hover());
    let paint = ui.painter();
    let dot_center = egui::pos2(r.left() + 8., r.center().y);
    paint.circle_filled(dot_center, 7., dot_color.gamma_multiply(0.18));
    paint.circle_filled(dot_center, 3.6, dot_color);
    let text_rect = Rect::from_min_max(egui::pos2(r.left() + 20., r.top()), r.right_bottom());
    text::paint_truncated(
        ui.painter(),
        text_rect,
        Align::Min,
        label,
        TextRole::Caption,
        true,
        p.subtext,
    );
}
