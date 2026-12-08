use crate::{
    components::{Icon, icon},
    text,
    tokens::{Radius, TextRole, Tone, palette},
};
use egui::{Align, Rect, Response, Sense, StrokeKind, Ui, Vec2, pos2, vec2};

/// Compact tinted status callout for inline warnings/errors inside cards and sidebars.
/// Renders a refined semantic container with a leading SF Symbol, semibold title, and calm
/// body copy rather than raw harsh colored text.
pub fn status_callout(
    ui: &mut Ui,
    tone: Tone,
    which: Icon,
    title: &str,
    description: &str,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let style = p.tone(tone);
    let total_w = ui.available_width().min(ui.max_rect().width()).max(80.);
    let pad_x = 8_f32;
    let pad_y = 6_f32;
    let icon_side = 12_f32;
    let gap = 5_f32;
    let title_w = (total_w - pad_x * 2. - icon_side - gap).max(32.);
    let body_w = (total_w - pad_x * 2.).max(32.);
    let title_m = text::measure_wrap(&ctx, title, TextRole::Caption, true, title_w);
    let title_h = title_m.height_pt.ceil().max(icon_side);
    let desc_m = if description.is_empty() {
        None
    } else {
        Some(text::measure_wrap(
            &ctx,
            description,
            TextRole::Caption,
            false,
            body_w,
        ))
    };
    let desc_gap = if desc_m.is_some() { 3_f32 } else { 0_f32 };
    let desc_h = desc_m.map_or(0., |m| m.height_pt.ceil());
    let total_h = pad_y * 2. + title_h + desc_gap + desc_h;
    let (rect, res) = ui.allocate_exact_size(vec2(total_w, total_h), Sense::hover());
    let paint = ui.painter_at(rect.expand(0.5));
    paint.rect(
        rect,
        Radius::CONTROL,
        style.bg,
        (1., style.border),
        StrokeKind::Inside,
    );
    let line_h = text::role_metrics(&ctx, TextRole::Caption, true)
        .line_height
        .max(icon_side);
    let icon_center_y = rect.top() + pad_y + line_h.min(title_h) * 0.5;
    icon(
        &paint,
        Rect::from_center_size(
            pos2(rect.left() + pad_x + icon_side * 0.5, icon_center_y),
            Vec2::splat(icon_side),
        ),
        which,
        style.fg,
    );
    let title_rect = Rect::from_min_size(
        pos2(rect.left() + pad_x + icon_side + gap, rect.top() + pad_y),
        vec2(title_w, title_h),
    );
    text::paint_wrapped(
        &paint.with_clip_rect(title_rect.expand(1.)),
        title_rect,
        Align::Min,
        title,
        TextRole::Caption,
        true,
        style.fg,
    );
    if desc_h > 0. {
        let desc_rect = Rect::from_min_size(
            pos2(rect.left() + pad_x, title_rect.bottom() + desc_gap),
            vec2(body_w, desc_h),
        );
        text::paint_wrapped(
            &paint.with_clip_rect(desc_rect.expand(1.)),
            desc_rect,
            Align::Min,
            description,
            TextRole::Caption,
            false,
            p.subtext,
        );
    }
    res
}
