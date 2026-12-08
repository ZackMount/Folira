use crate::{
    components::{Icon, icon, icon_button, icon_button_danger},
    motion::{Presence, ScalarTrack},
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, CursorIcon, Layout, Rect, Response, Sense, StrokeKind, Ui, Vec2, vec2};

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

#[derive(Clone, Copy)]
struct NoticeGeom {
    card_id: egui::Id,
    rect: Rect,
    pad_x: f32,
    badge_side: f32,
    right_col: f32,
    hovered: bool,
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
    let right_col = spec
        .time
        .map_or(0_f32, |t| {
            text::measure_line(&ctx, t, TextRole::MonoSmall, false)
                .width_pt
                .ceil()
                + 6.
        })
        .max(40_f32);
    // Exact single-allocation geometry prevents Frame/horizontal spacing drift across rows,
    // locking every row's right-aligned timestamp to the exact same X column.
    let total_w = ui.available_width().max(140.);
    let text_w = (total_w - pad_x * 2. - badge_side - gap * 2. - right_col).max(60.);
    let text_m = text::measure_wrap(&ctx, spec.message, TextRole::Body, false, text_w);
    let text_h = text_m.height_pt.ceil();
    let action_btn_h = (text::line_height(&ctx, TextRole::Caption, true).ceil() + 6.).max(20_f32);
    let action_h = if spec.action.is_some() {
        action_btn_h + 4_f32
    } else {
        0_f32
    };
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
        ui.painter(),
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
            vec2(btn_w, action_btn_h),
        );
        let res = ui
            .interact(btn_rect, card_id.with("action"), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        let hot = ScalarTrack::hover(&ctx, card_id.with("action-hot"), res.hovered());
        let style = p.tone(spec.tone);
        let paint = ui.painter();
        paint.rect(
            btn_rect,
            Radius::CONTROL,
            mix(style.bg, style.border, hot * 0.35),
            (1_f32, style.border),
            StrokeKind::Inside,
        );
        text::paint_line(
            paint,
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
    let (show_btn, btn_opacity, btn_blur) = if spec.elevated {
        (true, 1., 0.)
    } else {
        let rev = Presence::hover_reveal(&ctx, g.card_id.with("del"), g.hovered);
        (rev.alive, rev.opacity, rev.blur_radius)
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
    let layer = ui.layer_id();
    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
    let mut btn_ui = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(g.card_id.with("btn"))
            .max_rect(btn_rect)
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    let clicked = if spec.elevated {
        icon_button(&mut btn_ui, Icon::Close, spec.dismiss_tip, false).clicked()
    } else {
        icon_button_danger(&mut btn_ui, Icon::Close, spec.dismiss_tip).clicked()
    };
    if btn_opacity < 0.999 {
        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
        crate::layers::blur_layer_range(
            &ctx,
            layer,
            start,
            end,
            crate::layers::BlurSpec::new(ui.clip_rect(), btn_blur, btn_opacity),
        );
    }
    clicked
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
            let avail_w = ui.available_width().max(180.);
            ui.set_width(avail_w);
            let icon_size = 48.0_f32;
            let grip_w = 16.0_f32;
            let gap = Space::MD;
            let text_w = (avail_w - icon_size - grip_w - gap * 2.).max(80.);
            let title_m = text::measure_wrap(&ctx, title, TextRole::Heading, true, text_w);
            let sub_m = text::measure_wrap(&ctx, subtitle, TextRole::Caption, false, text_w);
            let text_gap = 3.0_f32;
            let text_h = title_m.height_pt + text_gap + sub_m.height_pt;
            let row_h = text_h.max(icon_size);
            let (row, _) = ui.allocate_exact_size(vec2(avail_w, row_h), Sense::hover());
            let cy = row.center().y;

            let icon_rect = Rect::from_center_size(
                egui::pos2(row.left() + icon_size * 0.5, cy),
                Vec2::splat(icon_size),
            );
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

            let text_left = row.left() + icon_size + gap;
            let text_top = cy - text_h * 0.5;
            let title_rect = Rect::from_min_size(
                egui::pos2(text_left, text_top),
                vec2(text_w, title_m.height_pt),
            );
            let sub_rect = Rect::from_min_size(
                egui::pos2(text_left, title_rect.bottom() + text_gap),
                vec2(text_w, sub_m.height_pt),
            );
            text::paint_wrapped(
                ui.painter(),
                title_rect,
                Align::Min,
                title,
                TextRole::Heading,
                true,
                p.text,
            );
            text::paint_wrapped(
                ui.painter(),
                sub_rect,
                Align::Min,
                subtitle,
                TextRole::Caption,
                false,
                p.subtext,
            );

            let grip_rect = Rect::from_center_size(
                egui::pos2(row.right() - grip_w * 0.5, cy),
                Vec2::splat(14.),
            );
            icon(ui.painter(), grip_rect, Icon::Detach, p.overlay);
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
