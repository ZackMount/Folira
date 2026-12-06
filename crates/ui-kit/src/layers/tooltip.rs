use super::{Z, area, transform};
use crate::{
    motion::Presence,
    text,
    tokens::{self, Radius, Space, TextRole, palette},
};
use egui::{Align, Context, Id, Pos2, Rect, Response, Vec2, pos2, vec2};
use std::hash::{DefaultHasher, Hash, Hasher};

const TOOLTIP_DELAY_SECS: f64 = 0.42;

#[derive(Clone, PartialEq, Eq)]
pub enum TooltipContent {
    Plain(String),
    Card {
        title: String,
        subtitle: Option<String>,
        rows: Vec<(String, String)>,
    },
}

#[derive(Clone)]
struct TooltipCandidate {
    key: u64,
    anchor: Rect,
    pointer: Pos2,
    content: TooltipContent,
}

#[derive(Clone, Default)]
struct TooltipState {
    candidate: Option<TooltipCandidate>,
    shown: Option<TooltipCandidate>,
    suppressed: bool,
}

fn state_id(ctx: &Context) -> Id {
    Id::new(("tooltip-host", ctx.viewport_id()))
}

fn hash_key(id: Id, salt: u64) -> u64 {
    let mut h = DefaultHasher::new();
    id.hash(&mut h);
    salt.hash(&mut h);
    h.finish()
}

pub fn offer_tooltip(res: &Response, salt: u64, build: impl FnOnce() -> TooltipContent) {
    if !res.hovered() || !res.enabled() {
        return;
    }
    let ctx = &res.ctx;
    if ctx.input(|i| i.pointer.any_down()) {
        return;
    }
    let pointer = ctx.pointer_hover_pos().unwrap_or_else(|| res.rect.center());
    let candidate = TooltipCandidate {
        key: hash_key(res.id, salt),
        anchor: res.rect,
        pointer,
        content: build(),
    };
    let sid = state_id(ctx);
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        state.candidate = Some(candidate);
    });
}

pub fn suppress_tooltips(ctx: &Context) {
    let sid = state_id(ctx);
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        state.suppressed = true;
        state.candidate = None;
    });
}

fn measure_card(ctx: &Context, content: &TooltipContent, max_w: f32) -> (Vec2, f32) {
    let pad = Space::MD;
    let inner_w = (max_w - 2. * pad).max(80.);
    match content {
        TooltipContent::Plain(text_str) => {
            let m = text::measure_wrap(ctx, text_str, TextRole::Caption, false, inner_w);
            let w = (m.width_pt.ceil() + 2. * pad).clamp(48., max_w);
            let h = (m.height_pt.ceil() + 2. * pad).max(26.);
            (vec2(w, h), (w - 2. * pad).max(20.))
        }
        TooltipContent::Card {
            title,
            subtitle,
            rows,
        } => {
            let mut max_left = 0_f32;
            let mut max_right = 0_f32;
            for (label, value) in rows {
                max_left = max_left.max(
                    text::measure_line(ctx, label, TextRole::Caption, false)
                        .width_pt
                        .ceil(),
                );
                max_right = max_right.max(
                    text::measure_line(ctx, value, TextRole::MonoSmall, false)
                        .width_pt
                        .ceil(),
                );
            }
            let row_w = if rows.is_empty() {
                260.
            } else {
                max_left + 18. + max_right
            };
            let w = row_w.clamp(260., inner_w.min(380.));
            let title_m = text::measure_wrap(ctx, title, TextRole::Body, true, w);
            let mut h = title_m.height_pt.ceil() + 6.;
            if let Some(sub) = subtitle {
                let sub_m = text::measure_wrap(ctx, sub, TextRole::MonoSmall, false, w);
                h += sub_m.height_pt.ceil() + 6.;
            }
            h += rows.len() as f32 * 20.;
            (vec2(w + 2. * pad, h + 2. * pad), w)
        }
    }
}

fn place_tooltip(screen: Rect, cand: &TooltipCandidate, size: Vec2) -> Pos2 {
    let margin = 8.;
    let use_pointer = cand.anchor.width() > 260. || cand.anchor.height() > 64.;
    let mut x = if use_pointer {
        cand.pointer.x + 14.
    } else {
        cand.anchor.left()
    };
    let mut y = if use_pointer {
        cand.pointer.y + 18.
    } else {
        cand.anchor.bottom() + 6.
    };
    if x + size.x > screen.right() - margin {
        x = if use_pointer {
            cand.pointer.x - size.x - 12.
        } else {
            screen.right() - margin - size.x
        };
    }
    if y + size.y > screen.bottom() - margin {
        y = if use_pointer {
            cand.pointer.y - size.y - 12.
        } else {
            cand.anchor.top() - size.y - 6.
        };
    }
    pos2(
        x.clamp(
            screen.left() + margin,
            (screen.right() - margin - size.x).max(screen.left() + margin),
        ),
        y.clamp(
            screen.top() + margin,
            (screen.bottom() - margin - size.y).max(screen.top() + margin),
        ),
    )
}

fn paint_tooltip_body(
    ctx: &Context,
    paint: &egui::Painter,
    rect: Rect,
    inner_w: f32,
    content: &TooltipContent,
) {
    let p = palette(ctx);
    let pad = Space::MD;
    match content {
        TooltipContent::Plain(text_str) => {
            let content_rect = Rect::from_min_size(
                rect.min + vec2(pad, pad),
                vec2(inner_w, rect.height() - 2. * pad),
            );
            text::paint_wrapped(
                paint,
                content_rect,
                Align::Min,
                text_str,
                TextRole::Caption,
                false,
                p.text,
            );
        }
        TooltipContent::Card {
            title,
            subtitle,
            rows,
        } => {
            let mut y = rect.top() + pad;
            let title_m = text::measure_wrap(ctx, title, TextRole::Body, true, inner_w);
            let title_rect = Rect::from_min_size(
                pos2(rect.left() + pad, y),
                vec2(inner_w, title_m.height_pt.ceil()),
            );
            text::paint_wrapped(
                paint,
                title_rect,
                Align::Min,
                title,
                TextRole::Body,
                true,
                p.text,
            );
            y += title_rect.height() + 6.;
            if let Some(sub) = subtitle {
                let sub_m = text::measure_wrap(ctx, sub, TextRole::MonoSmall, false, inner_w);
                let sub_rect = Rect::from_min_size(
                    pos2(rect.left() + pad, y),
                    vec2(inner_w, sub_m.height_pt.ceil()),
                );
                text::paint_wrapped(
                    paint,
                    sub_rect,
                    Align::Min,
                    sub,
                    TextRole::MonoSmall,
                    false,
                    p.subtext,
                );
                y += sub_rect.height() + 6.;
            }
            let max_left = rows
                .iter()
                .map(|(l, _)| {
                    text::measure_line(ctx, l, TextRole::Caption, false)
                        .width_pt
                        .ceil()
                })
                .fold(0_f32, f32::max);
            let left_w = (max_left + 10.).clamp(68., inner_w * 0.52);
            for (label, value) in rows {
                let row_rect = Rect::from_min_size(pos2(rect.left() + pad, y), vec2(inner_w, 20.));
                let (left_r, right_r) = row_rect.split_left_right_at_x(row_rect.left() + left_w);
                text::paint_truncated(
                    paint,
                    left_r,
                    Align::Min,
                    label,
                    TextRole::Caption,
                    false,
                    p.subtext,
                );
                text::paint_truncated(
                    paint,
                    right_r,
                    Align::Max,
                    value,
                    TextRole::MonoSmall,
                    false,
                    p.text,
                );
                y += 20.;
            }
        }
    }
}

pub fn show_tooltip(ctx: &Context) {
    let sid = state_id(ctx);
    let mut state = ctx
        .data(|d| d.get_temp::<TooltipState>(sid))
        .unwrap_or_default();
    let scrolling_or_pressing = ctx.input(|i| {
        i.pointer.any_down()
            || i.smooth_scroll_delta.length_sq() > 0.25
            || i.raw_scroll_delta.length_sq() > 0.25
    });
    let active_key = if state.suppressed || scrolling_or_pressing {
        None
    } else {
        state.candidate.as_ref().map(|c| c.key)
    };
    let dwell_id = sid.with("dwell");
    let ready_key = Presence::dwell(ctx, dwell_id, active_key, TOOLTIP_DELAY_SECS);
    let visible = ready_key.is_some();
    if visible {
        state.shown.clone_from(&state.candidate);
    }
    let presence_id = sid.with("presence");
    let frame = Presence::tooltip(ctx, presence_id, visible && state.shown.is_some());
    if !frame.alive {
        state.shown = None;
    } else if let Some(shown) = state.shown.as_ref() {
        let screen = ctx.content_rect();
        let max_w = (screen.width() - 32.).clamp(120., 360.);
        let (size, inner_w) = measure_card(ctx, &shown.content, max_w);
        let pos = place_tooltip(screen, shown, size) + vec2(0., frame.slide_y);
        let p = palette(ctx);
        let card = area(sid.with("area"), Z::Tooltip)
            .interactable(false)
            .fixed_pos(pos)
            .default_size(size)
            .show(ctx, |ui| {
                ui.multiply_opacity(frame.opacity);
                let rect = Rect::from_min_size(pos, size);
                tokens::shadow(ui.painter(), rect);
                ui.painter().rect(
                    rect,
                    Radius::CARD,
                    p.base,
                    (1., p.surface1),
                    egui::StrokeKind::Inside,
                );
                let paint = ui.painter_at(rect.shrink(1.));
                paint_tooltip_body(ctx, &paint, rect, inner_w, &shown.content);
                ui.allocate_exact_size(size, egui::Sense::hover());
            });
        ctx.set_transform_layer(
            card.response.layer_id,
            transform(card.response.rect.center(), frame.scale, Vec2::ZERO),
        );
    }
    state.candidate = None;
    state.suppressed = false;
    ctx.data_mut(|d| d.insert_temp(sid, state));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Accent, Look, Palette, apply};
    use egui::{Event, RawInput};

    #[test]
    fn tooltip_delays_entry_animates_exit_and_suppresses_on_transition() {
        let ctx = Context::default();
        apply(&ctx, Look::default(), Palette::new(true, Accent::Aurora));
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(600., 400.));
        let run = |time: f64, hover: bool, suppress: bool| -> Vec<String> {
            text::begin_capture(&ctx);
            let events = if hover {
                vec![Event::PointerMoved(pos2(40., 30.))]
            } else {
                vec![Event::PointerMoved(pos2(500., 350.))]
            };
            let _ = ctx.run(
                RawInput {
                    time: Some(time),
                    events,
                    screen_rect: Some(screen),
                    ..RawInput::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let (_, res) =
                            ui.allocate_exact_size(vec2(120., 30.), egui::Sense::hover());
                        offer_tooltip(&res, 0, || TooltipContent::Plain("Delayed tip".into()));
                    });
                    if suppress {
                        suppress_tooltips(ctx);
                    }
                    show_tooltip(ctx);
                },
            );
            text::take_captured(&ctx)
        };
        // Frame 0 registers widget bounds; hover begins at t=0.02 and must NOT flash immediately.
        assert_eq!(run(0.0, true, false), Vec::<String>::new());
        assert_eq!(run(0.02, true, false), Vec::<String>::new());
        assert_eq!(run(0.30, true, false), Vec::<String>::new());
        // After dwell delay (0.42s): shows smoothly with CoreText.
        let shown = run(0.50, true, false);
        assert!(shown.iter().any(|s| s.contains("Delayed tip")), "{shown:?}");
        // Layout transition suppresses immediately and animates out cleanly.
        let _ = run(0.55, true, true);
        let after_exit = run(1.20, true, true);
        assert!(after_exit.is_empty(), "{after_exit:?}");
    }
}
