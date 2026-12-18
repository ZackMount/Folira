use super::{Icon, badge_at, badge_size, icon, rotated_icon_at, tooltip};
use crate::{
    motion::ScalarTrack,
    text,
    tokens::{self, Radius, Space, TextRole, Tone, palette},
};
use egui::{Align, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

/// A two-line disclosure with a single focus target and a trailing status.
pub fn disclosure_row(
    ui: &mut Ui,
    leading: Icon,
    title: &str,
    subtitle: &str,
    status: Option<(&str, Tone)>,
    expanded: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let title_h = text::line_height(&ctx, TextRole::Body, true).ceil();
    let caption_h = text::line_height(&ctx, TextRole::Caption, false).ceil();
    let height = title_h + caption_h + 3. + Space::SM * 2.;
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width().max(1.), height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let hover = ScalarTrack::hover(&ctx, response.id.with("hover"), response.hovered());
    let press = ScalarTrack::hover(
        &ctx,
        response.id.with("press"),
        response.is_pointer_button_down_on(),
    );
    let paint = ui.painter();
    paint.rect_filled(
        rect,
        Radius::CONTROL,
        p.surface0.gamma_multiply(hover * 0.8 + press * 0.2),
    );
    let mut inner = rect.shrink2(vec2(Space::SM, 0.));
    let icon_edge = (height - Space::SM * 2.).min(26.);
    if rect.width() > 152. {
        let icon_box = Rect::from_center_size(
            pos2(inner.left() + icon_edge * 0.5, inner.center().y),
            Vec2::splat(icon_edge),
        );
        icon(
            paint,
            Rect::from_center_size(icon_box.center(), Vec2::splat(tokens::ICON + 5.)),
            leading,
            p.accent[0],
        );
        inner.min.x += icon_edge + Space::MD;
    }
    let chevron =
        Rect::from_center_size(pos2(inner.right() - 7., inner.center().y), Vec2::splat(14.));
    rotated_icon_at(
        ui,
        chevron,
        response.id.with("open"),
        expanded,
        Icon::ChevronRight,
        p.subtext,
        std::f32::consts::FRAC_PI_2,
    );
    inner.max.x = chevron.left() - Space::SM;
    let mut hidden = false;
    if let Some((label, tone)) = status {
        let size = badge_size(&ctx, label);
        if size.x + 100. <= inner.width() {
            let slot =
                Rect::from_center_size(pos2(inner.right() - size.x * 0.5, inner.center().y), size);
            badge_at(ui, slot, label, tone);
            inner.max.x = slot.left() - Space::MD;
        } else {
            hidden = true;
        }
    }
    let top = inner.top() + Space::SM;
    for (line, y, h, role, strong, color) in [
        (title, top, title_h, TextRole::Body, true, p.text),
        (
            subtitle,
            top + title_h + 3.,
            caption_h,
            TextRole::Caption,
            false,
            p.subtext,
        ),
    ] {
        let bounds = Rect::from_min_size(pos2(inner.left(), y), vec2(inner.width().max(1.), h));
        text::paint_truncated(paint, bounds, Align::Min, line, role, strong, color);
        hidden |= text::measure_line(&ctx, line, role, strong).width_pt > bounds.width();
    }
    if hidden {
        let mut tip = format!("{title}\n{subtitle}");
        if let Some((label, _)) = status {
            tip.push('\n');
            tip.push_str(label);
        }
        return tooltip(response, tip);
    }
    response
}
