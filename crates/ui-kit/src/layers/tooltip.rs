use super::{Z, transform};
use crate::{
    motion::Presence,
    text,
    tokens::{self, Radius, Space, TextRole, palette},
};
use egui::{Align, Context, Id, LayerId, Order, Pos2, Rect, Response, Vec2, pos2, vec2};
use std::hash::{DefaultHasher, Hash, Hasher};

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
    from_keyboard: bool,
    content: TooltipContent,
}

#[derive(Clone, Default)]
struct TooltipState {
    pointer_candidate: Option<TooltipCandidate>,
    focus_candidate: Option<TooltipCandidate>,
    shown: Option<TooltipCandidate>,
    suppressed: bool,
    kb_active: bool,
    kb_modality: bool,
    kb_focus_pass: u64,
    kb_focus_cur: Option<Rect>,
    kb_focus_prev: Option<Rect>,
    kb_suppressed_key: Option<u64>,
    last_pointer_pos: Option<Pos2>,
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

fn rects_match(a: Rect, b: Rect) -> bool {
    (a.min - b.min).length_sq() <= 4.0 && (a.max - b.max).length_sq() <= 4.0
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

fn keyboard_activation_or_escape(ctx: &Context) -> (bool, bool) {
    ctx.input(|i| {
        let mut activate = false;
        let mut escape = false;
        for ev in &i.events {
            if let egui::Event::Key {
                key,
                pressed: true,
                repeat: false,
                ..
            } = ev
            {
                match key {
                    egui::Key::Enter | egui::Key::Space => activate = true,
                    egui::Key::Escape => escape = true,
                    _ => {}
                }
            }
        }
        (activate, escape)
    })
}

pub(crate) fn set_keyboard_focus_active(ctx: &Context, visible: bool) {
    let sid = state_id(ctx);
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        state.kb_active = visible;
        state.kb_modality = visible;
        if !visible {
            state.kb_focus_cur = None;
            state.kb_focus_prev = None;
            state.kb_suppressed_key = None;
            state.focus_candidate = None;
        }
    });
}

pub(crate) fn note_keyboard_focus_rect(ctx: &Context, rect: Rect) {
    let sid = state_id(ctx);
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        state.kb_active = true;
        state.kb_focus_pass = pass;
        state.kb_focus_cur = Some(rect);
    });
}

pub fn offer_tooltip(res: &Response, salt: u64, build: impl FnOnce() -> TooltipContent) {
    if !res.enabled() {
        return;
    }
    let ctx = &res.ctx;
    // Never let background panels or chrome offer tooltips underneath an open popup/menu.
    if egui::Popup::is_any_open(ctx) && res.layer_id.order < Order::Foreground {
        return;
    }
    let sid = state_id(ctx);
    let pass = ctx.cumulative_pass_nr();
    let hovered = res.hovered() && !pointer_busy(ctx);
    let (kb_active, focus_target) = ctx.data(|d| {
        d.get_temp::<TooltipState>(sid)
            .filter(|state| state.kb_active)
            .map_or((false, None), |state| {
                let target = if state.kb_focus_pass == pass {
                    state.kb_focus_cur
                } else {
                    state.kb_focus_prev
                };
                (true, target)
            })
    });
    // Check `res.has_focus()` outside `ctx.data(...)` because egui's `has_focus()` acquires a
    // write lock via `ctx.input(...)` and would deadlock under a held read lock.
    let kb_focused =
        kb_active && (focus_target.is_some_and(|r| rects_match(r, res.rect)) || res.has_focus());
    if !hovered && !kb_focused {
        return;
    }
    let content = build();
    let key = hash_key(res.id, salt);
    let pointer = ctx.pointer_hover_pos().unwrap_or_else(|| res.rect.center());
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        if hovered {
            state.pointer_candidate = Some(TooltipCandidate {
                key,
                anchor: res.rect,
                pointer,
                layer_order: res.layer_id.order,
                from_keyboard: false,
                content: content.clone(),
            });
        }
        if kb_focused {
            state.focus_candidate = Some(TooltipCandidate {
                key,
                anchor: res.rect,
                pointer: res.rect.center(),
                layer_order: res.layer_id.order,
                from_keyboard: true,
                content,
            });
        }
    });
}

pub fn suppress_tooltips(ctx: &Context) {
    let sid = state_id(ctx);
    ctx.data_mut(|d| {
        let state = d.get_temp_mut_or_default::<TooltipState>(sid);
        state.suppressed = true;
        state.pointer_candidate = None;
        state.focus_candidate = None;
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
            let max_card_w = inner_w.min(400.);
            let w = row_w.clamp(260_f32.min(max_card_w), max_card_w);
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
    let use_pointer =
        !cand.from_keyboard && (cand.anchor.width() > 260. || cand.anchor.height() > 64.);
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
        let reserve_right = max_right.clamp(64., (inner_w * 0.45).max(64.));
        (inner_w - reserve_right).max(64.)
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

fn resolve_candidate(
    ctx: &Context,
    state: &mut TooltipState,
    pass: u64,
    popup_open: bool,
) -> (Option<TooltipCandidate>, bool) {
    if let Some(pos) = ctx.pointer_hover_pos() {
        let moved = state
            .last_pointer_pos
            .is_some_and(|prev| (pos - prev).length_sq() > 1.0)
            || ctx.input(|i| i.pointer.delta().length_sq() > 1.0);
        if moved {
            state.kb_modality = false;
        }
        state.last_pointer_pos = Some(pos);
    }

    let cur_focus = (state.kb_active && state.kb_focus_pass == pass)
        .then_some(state.kb_focus_cur)
        .flatten();
    let focus_moved = match (cur_focus, state.kb_focus_prev) {
        (Some(a), Some(b)) => !rects_match(a, b),
        (None, None) => false,
        _ => true,
    };
    if focus_moved {
        state.kb_modality = cur_focus.is_some();
        state.kb_suppressed_key = None;
        // When `c::tooltip` ran before `paint_focus_ring_if` on the frame focus arrived, discard
        // any stale previous-rect candidate and request one immediate follow-up frame so the
        // newly focused control starts its dwell timer cleanly without flashing the old target.
        let matched_new = cur_focus.is_some_and(|r| {
            state
                .focus_candidate
                .as_ref()
                .is_some_and(|c| rects_match(r, c.anchor))
        });
        if !matched_new {
            state.focus_candidate = None;
            if cur_focus.is_some() {
                ctx.request_repaint();
            }
        }
    }
    state.kb_focus_prev = cur_focus;
    state.kb_focus_cur = None;

    let (kb_activate, kb_escape) = keyboard_activation_or_escape(ctx);
    if popup_open {
        let bg = |c: &TooltipCandidate| c.layer_order < Order::Foreground;
        if state.pointer_candidate.as_ref().is_some_and(bg) {
            state.pointer_candidate = None;
        }
        if state.focus_candidate.as_ref().is_some_and(bg) {
            state.focus_candidate = None;
        }
    }

    if (kb_activate || kb_escape)
        && let Some(cand) = &state.focus_candidate
    {
        state.kb_suppressed_key = Some(cand.key);
    }
    if state
        .focus_candidate
        .as_ref()
        .is_some_and(|c| state.kb_suppressed_key == Some(c.key))
    {
        state.focus_candidate = None;
    }

    let chosen = if state.kb_active && state.kb_modality {
        state.focus_candidate.clone()
    } else {
        state.pointer_candidate.clone()
    };
    (chosen, kb_escape)
}

pub fn show_tooltip(ctx: &Context) {
    let sid = state_id(ctx);
    let pass = ctx.cumulative_pass_nr();
    let mut state = ctx
        .data(|d| d.get_temp::<TooltipState>(sid))
        .unwrap_or_default();
    let popup_open = egui::Popup::is_any_open(ctx);
    let secondary_active = ctx.input(|i| {
        i.pointer.secondary_down() || i.pointer.secondary_pressed() || i.pointer.secondary_clicked()
    });
    let (chosen, kb_escape) = resolve_candidate(ctx, &mut state, pass, popup_open);

    let dwell_id = sid.with("dwell");
    let presence_id = sid.with("presence");
    let layer_id = LayerId::new(Z::Tooltip.order(), sid.with("area"));
    // Dismiss background tooltips immediately on right-click, Escape, or open popup so they never
    // linger or cover context menus on Order::Tooltip.
    let hard_dismiss = secondary_active
        || kb_escape
        || (popup_open
            && state
                .shown
                .as_ref()
                .is_some_and(|s| s.layer_order < Order::Foreground));
    let delay_secs = f64::from(tokens::look(ctx).motion.overlays.tooltip_delay);
    if hard_dismiss {
        state.shown = None;
        Presence::forget(ctx, presence_id);
        let _ = Presence::dwell(ctx, dwell_id, None, delay_secs);
    }
    let active_key = if state.suppressed
        || hard_dismiss
        || (chosen.as_ref().is_some_and(|c| !c.from_keyboard) && pointer_busy(ctx))
    {
        None
    } else {
        chosen.as_ref().map(|c| c.key)
    };
    let ready_key = Presence::dwell(ctx, dwell_id, active_key, delay_secs);
    let visible = ready_key.is_some();
    if visible {
        state.shown = chosen;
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
        let start = ctx.graphics_mut(|g| g.entry(layer_id).next_idx());
        let painter = ctx.layer_painter(layer_id);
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
        let end = ctx.graphics_mut(|g| g.entry(layer_id).next_idx());
        let xform = transform(rect.center(), frame.scale, Vec2::ZERO);
        super::blur_layer_range(
            ctx,
            layer_id,
            start,
            end,
            super::BlurSpec::new(screen, frame.blur_radius, frame.opacity).with_transform(xform),
        );
        ctx.set_transform_layer(layer_id, egui::emath::TSTransform::IDENTITY);
    }
    state.pointer_candidate = None;
    state.focus_candidate = None;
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

    fn kb_tooltip_step(
        ctx: &Context,
        time: f64,
        focused: Option<u8>,
        events: Vec<Event>,
    ) -> (Vec<String>, Option<Rect>, Rect, Rect) {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(600., 400.));
        let mut rect_a = Rect::NOTHING;
        let mut rect_b = Rect::NOTHING;
        text::begin_capture(ctx);
        let out = ctx.run(
            RawInput {
                time: Some(time),
                events,
                screen_rect: Some(screen),
                ..RawInput::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        let a = crate::components::tooltip(
                            crate::components::pill(ui, "Hide folders", false),
                            "Hide all folders",
                        );
                        crate::components::paint_focus_ring_if(
                            ui,
                            a.rect,
                            a.rect.height() * 0.5,
                            focused == Some(0),
                        );
                        rect_a = a.rect;

                        let b = crate::components::tooltip(
                            crate::components::pill(ui, "Folders", false),
                            "Show folders only",
                        );
                        crate::components::paint_focus_ring_if(
                            ui,
                            b.rect,
                            b.rect.height() * 0.5,
                            focused == Some(1),
                        );
                        rect_b = b.rect;
                    });
                });
                show_tooltip(ctx);
            },
        );
        let tip_rect = out.shapes.iter().find_map(|cs| match &cs.shape {
            egui::Shape::Rect(r) if r.rect.top() >= rect_a.bottom() && r.stroke.width > 0. => {
                Some(r.rect)
            }
            _ => None,
        });
        (text::take_captured(ctx), tip_rect, rect_a, rect_b)
    }

    #[test]
    fn keyboard_focus_dwells_anchors_to_widget_and_dismisses_on_move_or_activate() {
        let ctx = Context::default();
        apply(&ctx, Look::default(), Palette::new(true, Accent::Aurora));
        let key_press = |key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };

        // Initial pointer parked far away; then keyboard navigation focuses "Folders" (slot 1).
        let _ = kb_tooltip_step(&ctx, 0.0, None, vec![Event::PointerMoved(pos2(540., 360.))]);
        crate::components::set_keyboard_focus_visible(&ctx, true);
        let (t1, _, _, _) = kb_tooltip_step(&ctx, 0.02, Some(1), vec![]);
        assert!(!t1.iter().any(|s| s.contains("Show folders only")));
        let (t2, _, _, _) = kb_tooltip_step(&ctx, 0.04, Some(1), vec![]);
        assert!(!t2.iter().any(|s| s.contains("Show folders only")));
        let (t3, tip_b, _, rect_b) = kb_tooltip_step(&ctx, 0.55, Some(1), vec![]);
        assert!(
            t3.iter().any(|s| s.contains("Show folders only")),
            "expected keyboard focus tooltip after dwell: {t3:?}"
        );
        let tip_b = tip_b.expect("tooltip frame rect");
        assert!(
            (tip_b.left() - rect_b.left()).abs() < 4.0
                && tip_b.top() >= rect_b.bottom()
                && tip_b.top() <= rect_b.bottom() + 20.0,
            "keyboard tooltip must anchor to focused widget rect_b={rect_b:?}, got {tip_b:?}"
        );

        // Activating with Space suppresses the tooltip on that control even if dwell elapses again.
        let _ = kb_tooltip_step(&ctx, 0.60, Some(1), vec![key_press(egui::Key::Space)]);
        let (after_space, _, _, _) = kb_tooltip_step(&ctx, 1.40, Some(1), vec![]);
        assert!(!after_space.iter().any(|s| s.contains("Show folders only")));

        // Moving keyboard focus to sibling slot 0 resets suppression and shows slot 0's tooltip.
        let _ = kb_tooltip_step(&ctx, 1.45, Some(0), vec![]);
        let _ = kb_tooltip_step(&ctx, 1.47, Some(0), vec![]);
        let (moved, tip_a, rect_a, rect_b) = kb_tooltip_step(&ctx, 2.05, Some(0), vec![]);
        assert!(moved.iter().any(|s| s.contains("Hide all folders")));
        assert!((tip_a.expect("sibling tooltip rect").left() - rect_a.left()).abs() < 4.0);

        // Escape dismisses immediately and suppresses re-opening on the same focused control.
        let (on_esc, _, _, _) =
            kb_tooltip_step(&ctx, 2.10, Some(0), vec![key_press(egui::Key::Escape)]);
        assert!(!on_esc.iter().any(|s| s.contains("Hide all folders")));
        let (after_esc, _, _, _) = kb_tooltip_step(&ctx, 2.80, Some(0), vec![]);
        assert!(!after_esc.iter().any(|s| s.contains("Hide all folders")));

        // Moving the mouse over slot 1 switches smoothly back to pointer hover tooltips.
        let _ = kb_tooltip_step(
            &ctx,
            2.85,
            Some(0),
            vec![Event::PointerMoved(rect_b.center())],
        );
        let (hovered, _, _, _) = kb_tooltip_step(
            &ctx,
            3.40,
            Some(0),
            vec![Event::PointerMoved(rect_b.center())],
        );
        assert!(hovered.iter().any(|s| s.contains("Show folders only")));
    }
}
