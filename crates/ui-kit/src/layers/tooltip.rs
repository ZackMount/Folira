use super::{Z, transform};
use crate::{
    motion::Presence,
    text,
    tokens::{self, Radius, Space, TextRole, palette},
};
use egui::{Align, Context, Id, LayerId, Order, Pos2, Rect, Response, Vec2, pos2, vec2};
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
    layer_order: Order,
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

fn pointer_busy(ctx: &Context) -> bool {
    ctx.input(|i| {
        let since_click = i.pointer.time_since_last_click();
        let clicked_since_move =
            since_click.is_finite() && since_click <= i.pointer.time_since_last_movement();
        i.pointer.any_down()
            || i.pointer.any_pressed()
            || i.pointer.any_released()
            || i.pointer.any_click()
            || clicked_since_move
            || i.smooth_scroll_delta.length_sq() > 0.25
            || i.raw_scroll_delta.length_sq() > 0.25
    })
}

pub fn offer_tooltip(res: &Response, salt: u64, build: impl FnOnce() -> TooltipContent) {
    if !res.hovered() || !res.enabled() {
        return;
    }
    let ctx = &res.ctx;
    // Never let background panels or chrome offer tooltips underneath an open popup/menu.
    if (egui::Popup::is_any_open(ctx) && res.layer_id.order < Order::Foreground)
        || pointer_busy(ctx)
    {
        return;
    }
    let pointer = ctx.pointer_hover_pos().unwrap_or_else(|| res.rect.center());
    let candidate = TooltipCandidate {
        key: hash_key(res.id, salt),
        anchor: res.rect,
        pointer,
        layer_order: res.layer_id.order,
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

fn card_row_height(ctx: &Context) -> f32 {
    let cap_h = text::line_height(ctx, TextRole::Caption, false);
    let mono_h = text::line_height(ctx, TextRole::MonoSmall, false);
    (cap_h.max(mono_h).ceil() + 4.).max(20.)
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
            let w = row_w.clamp(260., inner_w.min(400.));
            let title_m = text::measure_wrap(ctx, title, TextRole::Body, true, w);
            let mut h = title_m.height_pt.ceil();
            if let Some(sub) = subtitle {
                let sub_m = text::measure_wrap(ctx, sub, TextRole::MonoSmall, false, w);
                h += 4. + sub_m.height_pt.ceil();
            }
            if !rows.is_empty() {
                let row_h = card_row_height(ctx);
                h += 12. + rows.len() as f32 * row_h;
            }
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
            y += title_rect.height();
            if let Some(sub) = subtitle {
                y += 4.;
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
                y += sub_rect.height();
            }
            if rows.is_empty() {
                return;
            }
            paint_tooltip_card_rows(ctx, paint, rect, pad, inner_w, y, rows);
        }
    }
}

fn paint_tooltip_card_rows(
    ctx: &Context,
    paint: &egui::Painter,
    rect: Rect,
    pad: f32,
    inner_w: f32,
    mut y: f32,
    rows: &[(String, String)],
) {
    let p = palette(ctx);
    let div_y = (y + 6.).round();
    paint.line_segment(
        [
            pos2(rect.left() + pad, div_y),
            pos2(rect.right() - pad, div_y),
        ],
        (1_f32, p.surface0),
    );
    y += 12.;
    let max_left = rows
        .iter()
        .map(|(l, _)| {
            text::measure_line(ctx, l, TextRole::Caption, false)
                .width_pt
                .ceil()
        })
        .fold(0_f32, f32::max);
    let max_right = rows
        .iter()
        .map(|(_, v)| {
            text::measure_line(ctx, v, TextRole::MonoSmall, false)
                .width_pt
                .ceil()
        })
        .fold(0_f32, f32::max);
    let gap = 12.;
    let left_w = if max_left + gap + max_right <= inner_w {
        max_left + gap
    } else {
        (max_left + gap).clamp(64., (inner_w - 64.).max(64.))
    };
    let row_h = card_row_height(ctx);
    for (label, value) in rows {
        let row_rect = Rect::from_min_size(pos2(rect.left() + pad, y), vec2(inner_w, row_h));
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
        y += row_h;
    }
}

pub fn show_tooltip(ctx: &Context) {
    let sid = state_id(ctx);
    let mut state = ctx
        .data(|d| d.get_temp::<TooltipState>(sid))
        .unwrap_or_default();
    let popup_open = egui::Popup::is_any_open(ctx);
    let secondary_active = ctx.input(|i| {
        i.pointer.secondary_down() || i.pointer.secondary_pressed() || i.pointer.secondary_clicked()
    });
    if popup_open
        && state
            .candidate
            .as_ref()
            .is_some_and(|c| c.layer_order < Order::Foreground)
    {
        state.candidate = None;
    }
    let dwell_id = sid.with("dwell");
    let presence_id = sid.with("presence");
    let layer_id = LayerId::new(Z::Tooltip.order(), sid.with("area"));
    // Dismiss background tooltips immediately on right-click or open popup so they never
    // linger or cover context menus on Order::Tooltip.
    let hard_dismiss = secondary_active
        || (popup_open
            && state
                .shown
                .as_ref()
                .is_some_and(|s| s.layer_order < Order::Foreground));
    if hard_dismiss {
        state.shown = None;
        Presence::forget(ctx, presence_id);
        let _ = Presence::dwell(ctx, dwell_id, None, TOOLTIP_DELAY_SECS);
    }
    let active_key = if state.suppressed || hard_dismiss || pointer_busy(ctx) {
        None
    } else {
        state.candidate.as_ref().map(|c| c.key)
    };
    let ready_key = Presence::dwell(ctx, dwell_id, active_key, TOOLTIP_DELAY_SECS);
    let visible = ready_key.is_some();
    if visible {
        state.shown.clone_from(&state.candidate);
    }
    let frame = Presence::tooltip(ctx, presence_id, visible && state.shown.is_some());
    if !frame.alive {
        state.shown = None;
        ctx.set_transform_layer(layer_id, egui::emath::TSTransform::IDENTITY);
    } else if let Some(shown) = state.shown.as_ref() {
        let screen = ctx.content_rect();
        let max_w = (screen.width() - 32.).clamp(120., 420.);
        let (size, inner_w) = measure_card(ctx, &shown.content, max_w);
        let pos = place_tooltip(screen, shown, size) + vec2(0., frame.slide_y);
        let rect = Rect::from_min_size(pos, size);
        let p = palette(ctx);
        // Paint directly to Order::Tooltip without registering an Area/WidgetRect so a
        // floating tooltip can never steal hit-testing or close menus beneath it.
        let mut painter = ctx.layer_painter(layer_id);
        painter.set_opacity(frame.opacity);
        tokens::shadow(&painter, rect);
        painter.rect(
            rect,
            Radius::CARD,
            p.base,
            (1., p.surface1),
            egui::StrokeKind::Inside,
        );
        let body_painter = painter.with_clip_rect(rect.shrink(1.));
        paint_tooltip_body(ctx, &body_painter, rect, inner_w, &shown.content);
        ctx.set_transform_layer(layer_id, transform(rect.center(), frame.scale, Vec2::ZERO));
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

    fn pointer_btn(pos: Pos2, button: egui::PointerButton, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn run_menu_frame(
        ctx: &Context,
        time: f64,
        events: Vec<Event>,
        action_clicked: &mut bool,
    ) -> (Vec<String>, bool, Option<Rect>) {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(600., 400.));
        let mut action_rect = None;
        text::begin_capture(ctx);
        let _ = ctx.run(
            RawInput {
                time: Some(time),
                events,
                screen_rect: Some(screen),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let (_, primary) =
                            ui.allocate_exact_size(vec2(160., 40.), egui::Sense::click());
                        offer_tooltip(&primary, 1, || TooltipContent::Plain("Delayed tip".into()));
                        primary.context_menu(|ui| {
                            let item = crate::components::menu_item(
                                ui,
                                "Menu action",
                                crate::components::MenuItemSpec::default(),
                            );
                            action_rect = Some(item.rect);
                            if item.clicked() {
                                *action_clicked = true;
                                ui.close();
                            }
                        });
                        let (_, adjacent) =
                            ui.allocate_exact_size(vec2(160., 40.), egui::Sense::click());
                        offer_tooltip(&adjacent, 2, || {
                            TooltipContent::Plain("Adjacent tip".into())
                        });
                    });
                });
                show_tooltip(ctx);
            },
        );
        (
            text::take_captured(ctx),
            egui::Popup::is_any_open(ctx),
            action_rect,
        )
    }

    #[test]
    fn context_menu_dismisses_tooltip_immediately_and_blocks_dwell_while_open() {
        let ctx = Context::default();
        apply(&ctx, Look::default(), Palette::new(true, Accent::Aurora));
        let target_pos = pos2(80., 30.);
        let adjacent_pos = pos2(260., 30.);
        let mut clicked = false;

        let _ = run_menu_frame(
            &ctx,
            0.0,
            vec![Event::PointerMoved(target_pos)],
            &mut clicked,
        );
        let _ = run_menu_frame(
            &ctx,
            0.02,
            vec![Event::PointerMoved(target_pos)],
            &mut clicked,
        );
        let (shown, open, _) = run_menu_frame(
            &ctx,
            0.50,
            vec![Event::PointerMoved(target_pos)],
            &mut clicked,
        );
        assert!(!open && shown.iter().any(|s| s.contains("Delayed tip")));
        assert!(
            ctx.layer_id_at(target_pos)
                .is_none_or(|layer| layer.order != Order::Tooltip)
        );

        let (on_press, _, _) = run_menu_frame(
            &ctx,
            0.55,
            vec![pointer_btn(
                target_pos,
                egui::PointerButton::Secondary,
                true,
            )],
            &mut clicked,
        );
        assert!(!on_press.iter().any(|s| s.contains("Delayed tip")));
        let (on_release, open, mut menu_rect) = run_menu_frame(
            &ctx,
            0.60,
            vec![pointer_btn(
                target_pos,
                egui::PointerButton::Secondary,
                false,
            )],
            &mut clicked,
        );
        assert!(open && on_release.iter().any(|s| s.contains("Menu action")));
        assert!(!on_release.iter().any(|s| s.contains("Delayed tip")));

        for t in [0.70, 0.95, 1.35, 1.80] {
            let (captured, open, rect) = run_menu_frame(
                &ctx,
                t,
                vec![Event::PointerMoved(adjacent_pos)],
                &mut clicked,
            );
            assert!(open, "context menu closed unexpectedly at t={t}");
            menu_rect = rect.or(menu_rect);
            assert!(
                !captured
                    .iter()
                    .any(|s| s.contains("Adjacent tip") || s.contains("Delayed tip")),
                "tooltip fought open menu at t={t}: {captured:?}"
            );
        }

        let click_pos = menu_rect.expect("menu action rect").center();
        let _ = run_menu_frame(
            &ctx,
            1.85,
            vec![
                Event::PointerMoved(click_pos),
                pointer_btn(click_pos, egui::PointerButton::Primary, true),
            ],
            &mut clicked,
        );
        let (_, open_after, _) = run_menu_frame(
            &ctx,
            1.88,
            vec![pointer_btn(click_pos, egui::PointerButton::Primary, false)],
            &mut clicked,
        );
        assert!(clicked && !open_after);
    }

    #[test]
    fn tooltip_card_scales_rows_cleanly_at_max_font_size() {
        let ctx = Context::default();
        crate::fonts::install(&ctx, true).unwrap();
        apply(
            &ctx,
            Look {
                text_size: *tokens::TEXT.end(),
                reduce_motion: true,
                ..Look::default()
            },
            Palette::new(false, Accent::Monochrome),
        );
        let content = TooltipContent::Card {
            title: "Parallels".into(),
            subtitle: Some("/Users/zack/Parallels".into()),
            rows: vec![
                ("逻辑大小".into(), "244.2 GB".into()),
                ("物理占用".into(), "178.9 GB".into()),
                ("占卷比例".into(), "22.16%".into()),
                ("文件".into(), "1,284".into()),
                ("文件夹".into(), "96".into()),
                ("创建时间".into(), "2024-06-15 09:12".into()),
                ("修改时间".into(), "2026-12-07 21:36".into()),
            ],
        };
        let (size, inner_w) = measure_card(&ctx, &content, 420.);
        assert!(
            size.y > 7. * 22. + 40.,
            "card height should expand for 18pt rows: {size:?}"
        );
        assert!(
            inner_w >= 260. && size.x <= 420.5,
            "card width out of range at 18pt: size={size:?} inner_w={inner_w}"
        );
    }
}
