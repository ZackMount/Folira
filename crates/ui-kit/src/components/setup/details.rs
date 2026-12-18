use super::{Icon, icon};
use crate::{
    motion::{Presence, ScalarTrack},
    text,
    tokens::{Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Context, Rect, Response, Sense, StrokeKind, Ui, Vec2, pos2, vec2};
use std::borrow::Cow;

#[derive(Clone, Copy)]
pub struct Notice<'a> {
    pub icon: Icon,
    pub tone: Tone,
    pub title: Option<&'a str>,
    pub body: &'a str,
    pub detail: Option<&'a str>,
}

struct NoticeLayout<'a> {
    height: f32,
    symbol: Rect,
    title: Option<Rect>,
    body: Rect,
    paragraph: Cow<'a, str>,
}

impl<'a> Notice<'a> {
    fn layout(self, ctx: &Context, width: f32) -> NoticeLayout<'a> {
        let side = text::line_height(ctx, TextRole::Body, true).ceil().max(20.);
        let inset = side + Space::SM;
        let paragraph = match self.detail {
            Some(detail) => Cow::Owned(format!("{} {detail}", self.body)),
            None => Cow::Borrowed(self.body),
        };
        let title = self.title.map(|label| {
            let available = (width - inset).floor().max(1.);
            let h = text::measure_wrap(ctx, label, TextRole::Body, true, available)
                .height_pt
                .ceil();
            Rect::from_min_size(pos2(inset, 0.), vec2(available, h))
        });
        // Only the first line reserves the icon column. The explanation
        // starts flush with the left edge of the section.
        let start = title.map_or(pos2(inset, 0.), |r| pos2(0., r.bottom() + Space::SM));
        let available = (width - start.x).floor().max(1.);
        let height = text::measure_wrap(ctx, &paragraph, TextRole::Caption, false, available)
            .height_pt
            .ceil();
        let body = Rect::from_min_size(start, vec2(available, height));
        let line = if title.is_some() {
            text::line_height(ctx, TextRole::Body, true)
        } else {
            text::line_height(ctx, TextRole::Caption, false)
        };
        let symbol = Rect::from_center_size(pos2(side * 0.5, line.ceil() * 0.5), Vec2::splat(side));
        NoticeLayout {
            height: body.bottom(),
            symbol,
            title,
            body,
            paragraph,
        }
    }

    #[must_use]
    pub fn height(self, ctx: &Context, width: f32) -> f32 {
        self.layout(ctx, width).height
    }

    pub fn show(self, ui: &mut Ui) {
        let width = ui.available_width();
        let layout = self.layout(ui.ctx(), width);
        let (r, _) = ui.allocate_exact_size(vec2(width, layout.height), Sense::hover());
        let shift = r.min.to_vec2();
        let p = palette(ui.ctx());
        let secondary = mix(p.text, p.backdrop_bottom, 0.37);
        let tint = match self.tone {
            Tone::Warning => p.peach,
            Tone::Success => p.green,
            Tone::Info => p.blue,
            Tone::Neutral => secondary,
            _ => p.tone(self.tone).fg,
        };
        icon(
            ui.painter(),
            layout.symbol.translate(shift),
            self.icon,
            tint,
        );
        if let (Some(label), Some(bounds)) = (self.title, layout.title) {
            text::paint_wrapped(
                ui.painter(),
                bounds.translate(shift),
                Align::Min,
                label,
                TextRole::Body,
                true,
                p.text,
            );
        }
        super::paragraph(
            ui,
            layout.body.translate(shift),
            Align::Min,
            &layout.paragraph,
            TextRole::Caption,
            secondary,
        );
    }
}

pub fn divider(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.), Sense::hover());
    ui.painter()
        .rect_filled(r, 0., palette(ui.ctx()).text.gamma_multiply(0.10));
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ActionState {
    Hidden,
    Disabled,
    Enabled,
}

#[derive(Clone, Copy)]
pub struct ActionPair<'a> {
    pub state: ActionState,
    pub first: (Icon, &'a str),
    pub second: (Icon, &'a str),
}

struct PairLayout {
    first: Rect,
    second: Rect,
}

const GLYPH: f32 = 16.;
const GAP: f32 = Space::SM;
const INSET: f32 = 14.;

impl ActionPair<'_> {
    fn layout(self, ctx: &Context, width: f32) -> PairLayout {
        let half = ((width - Space::MD) * 0.5).floor();
        let needed = [self.first.1, self.second.1].map(|label| {
            text::measure_line(ctx, label, TextRole::Body, true)
                .width_pt
                .ceil()
                + GLYPH
                + GAP
                + 2. * INSET
        });
        let stacked = needed[0].max(needed[1]) > half;
        let w = if stacked { width } else { half };
        let lines = [self.first.1, self.second.1].map(|label| {
            text::measure_wrap(
                ctx,
                label,
                TextRole::Body,
                true,
                (w - GLYPH - GAP - 2. * INSET).max(1.),
            )
            .height_pt
            .ceil()
        });
        let h = (lines[0].max(lines[1]) + 16.).max(34.);
        let size = vec2(w, h);
        let first = Rect::from_min_size(egui::Pos2::ZERO, size);
        let second = if stacked {
            first.translate(vec2(0., h + Space::MD))
        } else {
            first.translate(vec2(width - w, 0.))
        };
        PairLayout { first, second }
    }

    #[must_use]
    pub fn height(self, ctx: &Context, width: f32) -> f32 {
        if self.state == ActionState::Hidden {
            return 0.;
        }
        self.layout(ctx, width).second.bottom() + Space::LG
    }

    pub fn show(self, ui: &mut Ui, animate: bool) -> Option<(Response, Response)> {
        let id = ui.make_persistent_id("setup-actions");
        let visible = self.state != ActionState::Hidden;
        let frame = Presence::section(ui.ctx(), id, visible, animate);
        if !frame.alive {
            return None;
        }
        let width = ui.available_width();
        let layout = self.layout(ui.ctx(), width);
        let height = layout.second.bottom();
        let revealed = (height + Space::LG) * frame.progress;
        let (slot, _) = ui.allocate_exact_size(vec2(width, revealed), Sense::hover());
        // Keep both labels whole. While the divider moves down, use only
        // its clear margin, never the text region below it.
        let opacity = crate::motion::row_reveal_opacity(revealed, height, Space::LG);
        let origin = slot.min.to_vec2() + vec2(0., (revealed - height).max(0.));
        let enabled = self.state == ActionState::Enabled;
        let button = |local: Rect, item, primary| {
            let bounds = local.translate(origin);
            let sense = if enabled && opacity >= 0.9 {
                Sense::click()
            } else {
                Sense::hover()
            };
            let hit = ui.interact(bounds, id.with(primary), sense);
            if opacity > 0. {
                paint_action(ui, &hit, item, primary, enabled, opacity);
            }
            hit
        };
        let first = button(layout.first, self.first, true);
        let second = button(layout.second, self.second, false);
        enabled.then_some((first, second))
    }
}

fn paint_action(
    ui: &Ui,
    hit: &Response,
    (glyph, label): (Icon, &str),
    primary: bool,
    enabled: bool,
    opacity: f32,
) {
    let p = palette(ui.ctx());
    let hover = ScalarTrack::hover(ui.ctx(), hit.id.with("hover"), enabled && hit.hovered());
    let press = ScalarTrack::hover(
        ui.ctx(),
        hit.id.with("press"),
        enabled && hit.is_pointer_button_down_on(),
    );
    let normal = if primary {
        mix(p.elevated_control, p.blue, if p.dark { 0.19 } else { 0.09 })
    } else {
        p.elevated_control
    };
    let tint = if primary { p.blue } else { p.text };
    let bg = mix(normal, tint, 0.06 * hover + 0.08 * press);
    let stroke = tint.gamma_multiply(if primary { 0.32 } else { 0.16 });
    let fg = if primary {
        mix(p.blue, p.text, if p.dark { 0.18 } else { 0.16 })
    } else {
        p.text
    };
    let button = hit.rect;
    let mut paint = ui.painter().clone();
    paint.multiply_opacity(if enabled { opacity } else { opacity * 0.48 });
    paint.rect(button, Radius::CARD, bg, (1., stroke), StrokeKind::Inside);
    let available = (button.width() - 2. * INSET - GLYPH - GAP).max(1.);
    let measured = text::measure_line(ui.ctx(), label, TextRole::Body, true)
        .width_pt
        .ceil();
    let label_width = measured.min(available);
    let left = (button.center().x - (label_width + GLYPH + GAP) * 0.5).round();
    let symbol = Rect::from_center_size(
        pos2(left + GLYPH * 0.5, button.center().y),
        Vec2::splat(GLYPH),
    );
    icon(&paint, symbol, glyph, fg);
    let center = pos2(symbol.right() + GAP + label_width * 0.5, button.center().y);
    if measured <= available {
        let bounds = Rect::from_center_size(center, vec2(label_width, button.height()));
        text::paint_line(
            &paint,
            bounds,
            Align::Center,
            label,
            TextRole::Body,
            true,
            fg,
        );
    } else {
        let label_height = text::measure_wrap(ui.ctx(), label, TextRole::Body, true, label_width)
            .height_pt
            .ceil();
        text::paint_wrapped(
            &paint,
            Rect::from_center_size(center, vec2(label_width, label_height)),
            Align::Center,
            label,
            TextRole::Body,
            true,
            fg,
        );
    }
    hit.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{FOCUS_RING_BLEED, Look, Palette, apply};

    #[test]
    fn icons_share_the_heading_line_and_paragraphs_use_the_full_width() {
        let ctx = Context::default();
        for text_size in [11., 13., 18.] {
            let look = Look {
                text_size,
                ..Look::default()
            };
            apply(&ctx, look, Palette::new(false, look.accent));
            for (icon, title, detail) in [
                (Icon::PauseCircle, "索引已暂停", None),
                (Icon::Shield, "我们重视您的隐私", Some("共享范围由您决定。")),
            ] {
                let notice = Notice {
                    icon,
                    tone: Tone::Neutral,
                    title: Some(title),
                    body: "索引、搜索和分析在本机完成。",
                    detail,
                };
                let wide = notice.layout(&ctx, 500.);
                let title = wide.title.expect("heading");
                assert!(wide.symbol.right() < title.left());
                assert!((wide.symbol.center().y - title.center().y).abs() <= 1.);
                for layout in [wide, notice.layout(&ctx, 154.)] {
                    let heading = layout.title.expect("heading");
                    assert!(layout.body.top() > heading.bottom().max(layout.symbol.bottom()));
                    assert_eq!(layout.body.left().to_bits(), layout.symbol.left().to_bits());
                    assert_eq!(layout.body.right().to_bits(), heading.right().to_bits());
                    assert_eq!(layout.body.bottom().to_bits(), layout.height.to_bits());
                }
            }
        }
    }

    #[test]
    fn a_notice_without_a_heading_keeps_the_icon_beside_the_first_line() {
        let ctx = Context::default();
        let look = Look::default();
        apply(&ctx, look, Palette::new(false, look.accent));
        let notice = Notice {
            icon: Icon::Info,
            tone: Tone::Neutral,
            title: None,
            body: "Full access also permits reading and editing protected data.",
            detail: None,
        };
        let wide = notice.layout(&ctx, 500.);
        let narrow = notice.layout(&ctx, 160.);
        assert_eq!(wide.symbol, narrow.symbol);
        assert_eq!(wide.body.min, narrow.body.min);
        assert!(narrow.height > wide.height);
        assert!(narrow.symbol.right() < narrow.body.left());
    }

    #[test]
    fn long_actions_stack_and_keep_their_icons_and_focus_rings_inside_the_column() {
        let ctx = Context::default();
        let look = Look {
            text_size: 18.,
            ..Look::default()
        };
        apply(&ctx, look, Palette::new(false, look.accent));
        let actions = ActionPair {
            state: ActionState::Enabled,
            first: (Icon::Refresh, "Zugriff erneut prüfen"),
            second: (Icon::Restart, "Folira neu starten…"),
        };
        for width in [500., 260., 200.] {
            let pair = actions.layout(&ctx, width);
            let column = Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(width, actions.height(&ctx, width) - Space::LG),
            );
            assert!(column.contains_rect(pair.first) && column.contains_rect(pair.second));
            assert!(
                !pair
                    .first
                    .expand(FOCUS_RING_BLEED)
                    .intersects(pair.second.expand(FOCUS_RING_BLEED))
            );
            if width < 300. {
                assert!(pair.second.top() > pair.first.bottom());
                assert_eq!(pair.first.width().to_bits(), width.to_bits());
            }
            for (rect, label) in [
                (pair.first, actions.first.1),
                (pair.second, actions.second.1),
            ] {
                let text_width = rect.width() - GLYPH - GAP - 2. * INSET;
                let h = text::measure_wrap(&ctx, label, TextRole::Body, true, text_width).height_pt;
                assert!(h <= rect.height() - 2. * FOCUS_RING_BLEED);
            }
        }
    }
    #[test]
    fn hidden_or_partly_revealed_actions_cannot_take_pointer_clicks() {
        let ctx = Context::default();
        let look = Look::default();
        apply(&ctx, look, Palette::new(false, look.accent));
        let render = |time, state, animate| {
            let mut clickable = false;
            let mut height = 0.;
            let output = ctx.run(
                egui::RawInput {
                    time: Some(time),
                    ..egui::RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(egui::Frame::NONE)
                        .show(ctx, |ui| {
                            ui.set_width(500.);
                            ui.spacing_mut().item_spacing.y = 0.;
                            let pair = ActionPair {
                                state,
                                first: (Icon::Refresh, "Re-check access"),
                                second: (Icon::Restart, "Restart Folira…"),
                            };
                            let top = ui.cursor().top();
                            if let Some((a, b)) = pair.show(ui, animate) {
                                assert_eq!(a.sense, b.sense);
                                clickable = a.sense.senses_click();
                            }
                            height = ui.cursor().top() - top;
                        });
                },
            );
            assert_ne!(output.shapes.len(), 0);
            (clickable, height)
        };
        let hidden = render(0., ActionState::Hidden, false);
        let beginning = render(0.1, ActionState::Enabled, true);
        let intermediate = render(0.13, ActionState::Enabled, true);
        let settled = render(0.8, ActionState::Enabled, true);
        assert!(!hidden.0 && !beginning.0 && !intermediate.0 && settled.0);
        assert!(intermediate.1 > hidden.1 && intermediate.1 < settled.1);
        let disabled = render(0.85, ActionState::Disabled, true);
        assert!(!disabled.0);
        assert_eq!(disabled.1.to_bits(), settled.1.to_bits());
        assert!(!render(0.9, ActionState::Hidden, true).0);
        assert_eq!(render(1., ActionState::Enabled, false), settled);
    }
}
