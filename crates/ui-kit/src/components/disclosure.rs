use super::{Icon, badge_at, badge_size, icon, rotated_icon_at, tooltip};
use crate::{
    motion::ScalarTrack,
    text,
    tokens::{self, Radius, Space, TextRole, Tone, palette},
};
use egui::{Align, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy)]
pub enum DisclosureCaption<'a> {
    Truncate(&'a str),
    Wrap(&'a str),
}

/// A disclosure with a single focus target and a trailing status.
pub fn disclosure_row(
    ui: &mut Ui,
    leading: Icon,
    title: &str,
    caption: DisclosureCaption<'_>,
    status: Option<(&str, Tone)>,
    expanded: bool,
) -> Response {
    let ctx = ui.ctx().clone();
    let p = palette(&ctx);
    let width = ui.available_width().max(1.);
    let icon_edge = 26.;
    let leading_w = if width > 152. {
        icon_edge + Space::MD
    } else {
        0.
    };
    let body_w = (width - leading_w - 3. * Space::SM - 14.).floor().max(1.);
    let badge = status
        .map(|(label, tone)| (label, tone, badge_size(&ctx, label)))
        .filter(|(_, _, size)| size.x + 100. <= body_w);
    let mut title_h = text::line_height(&ctx, TextRole::Body, true).ceil();
    let wrap = matches!(caption, DisclosureCaption::Wrap(_));
    let (subtitle, caption_h) = match caption {
        DisclosureCaption::Truncate(label) => (
            label,
            text::line_height(&ctx, TextRole::Caption, false).ceil(),
        ),
        DisclosureCaption::Wrap(label) => {
            // Keep the badge on the heading line so changing its value never
            // changes the explanation's line breaks.
            title_h = title_h.max(badge.map_or(0., |(_, _, size)| size.y));
            (
                label,
                text::measure_wrap(&ctx, label, TextRole::Caption, false, body_w)
                    .height_pt
                    .ceil(),
            )
        }
    };
    let height = title_h + caption_h + 3. + Space::SM * 2.;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let mut inner = paint_chrome(ui, &response, leading, leading_w, expanded);
    let paint = ui.painter();
    let top = inner.top() + Space::SM;
    let mut hidden = status.is_some() && badge.is_none();
    if let Some((label, tone, size)) = badge {
        let center = if wrap {
            top + title_h * 0.5
        } else {
            inner.center().y
        };
        let slot = Rect::from_center_size(pos2(inner.right() - size.x * 0.5, center), size);
        badge_at(ui, slot, label, tone);
        inner.max.x = slot.left() - Space::MD;
    }
    let heading = Rect::from_min_size(
        pos2(inner.left(), top),
        vec2(inner.width().max(1.), title_h),
    );
    text::paint_truncated(
        paint,
        heading,
        Align::Min,
        title,
        TextRole::Body,
        true,
        p.text,
    );
    hidden |= text::measure_line(&ctx, title, TextRole::Body, true).width_pt > heading.width();
    let width = if wrap { body_w } else { heading.width() };
    let bounds = Rect::from_min_size(
        pos2(inner.left(), heading.bottom() + 3.),
        vec2(width, caption_h),
    );
    let draw = if wrap {
        text::paint_wrapped
    } else {
        text::paint_truncated
    };
    draw(
        paint,
        bounds,
        Align::Min,
        subtitle,
        TextRole::Caption,
        false,
        p.subtext,
    );
    hidden |=
        !wrap && text::measure_line(&ctx, subtitle, TextRole::Caption, false).width_pt > width;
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

fn paint_chrome(
    ui: &Ui,
    response: &Response,
    leading: Icon,
    leading_w: f32,
    expanded: bool,
) -> Rect {
    let ctx = ui.ctx();
    let p = palette(ctx);
    let rect = response.rect;
    let icon_edge = leading_w - Space::MD;
    let hover = ScalarTrack::hover(ctx, response.id.with("hover"), response.hovered());
    let press = ScalarTrack::hover(
        ctx,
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
    if leading_w > 0. {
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
        inner.min.x += leading_w;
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
    inner
}
