//! macOS already delivers precise point deltas, including trackpad momentum.
//! egui would treat larger ones as coarse wheel notches and keep moving after
//! an abrupt reversal. Preserve the original events for direct pan consumers.
use egui::{Context, Event, Modifiers, MouseWheelUnit, Plugin, RawInput, Vec2, vec2};

#[derive(Default)]
struct PointScroll {
    zoom: Modifiers,
    points: Vec<Vec2>,
}

fn points(events: &mut [Event]) -> impl Iterator<Item = (&mut Vec2, Modifiers)> {
    events.iter_mut().filter_map(|event| match event {
        Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta,
            modifiers,
        } => Some((delta, *modifiers)),
        _ => None,
    })
}

impl Plugin for PointScroll {
    fn debug_name(&self) -> &'static str {
        "Folira point scrolling"
    }

    fn setup(&mut self, ctx: &Context) {
        self.zoom = ctx.options(|o| o.input_options.zoom_modifier);
    }

    fn input_hook(&mut self, input: &mut RawInput) {
        self.points.clear();
        for (delta, modifiers) in points(&mut input.events) {
            self.points.push(*delta);
            // Retain egui's scroll timing and zoom routing without feeding the
            // delayed notch accumulator. Line and page events are untouched.
            if !modifiers.matches_any(self.zoom) && delta.x.abs() + delta.y.abs() >= 8. {
                *delta = delta.clamp(Vec2::splat(-1.), Vec2::splat(1.));
            }
        }
    }

    fn on_begin_pass(&mut self, ctx: &Context) {
        if self.points.is_empty() {
            return;
        }
        let options = ctx.options(|o| o.input_options);
        ctx.input_mut(|i| {
            for ((delta, modifiers), &full) in points(&mut i.raw.events).zip(&self.points) {
                let extra = full - *delta;
                *delta = full;
                let horizontal = modifiers.matches_any(options.horizontal_scroll_modifier);
                let vertical = modifiers.matches_any(options.vertical_scroll_modifier);
                let displacement = match (horizontal, vertical) {
                    (true, false) => vec2(extra.x + extra.y, 0.),
                    (false, true) => vec2(0., extra.x + extra.y),
                    _ => extra,
                };
                i.raw_scroll_delta += displacement;
                i.smooth_scroll_delta += displacement;
            }
            for ((delta, _), full) in points(&mut i.events).zip(self.points.drain(..)) {
                *delta = full;
            }
        });
    }
}

pub fn install(ctx: &Context) {
    ctx.add_plugin(PointScroll::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Id, Pos2, RawInput, Rect};
    fn wheel(unit: MouseWheelUnit, delta: Vec2, modifiers: Modifiers) -> Event {
        Event::MouseWheel {
            unit,
            delta,
            modifiers,
        }
    }

    #[test]
    fn pixel_momentum_is_applied_once_with_no_tail_or_reversal_lag() {
        let ctx = Context::default();
        install(&ctx);
        let a = wheel(MouseWheelUnit::Point, vec2(6.5, 320.25), Modifiers::NONE);
        let b = wheel(MouseWheelUnit::Point, vec2(1., -12.), Modifiers::SHIFT);
        for (events, expected) in [
            (vec![a.clone(), b], vec2(-4.5, 320.25)),
            (
                vec![wheel(
                    MouseWheelUnit::Point,
                    vec2(0., -302.),
                    Modifiers::NONE,
                )],
                vec2(0., -302.),
            ),
            (
                vec![wheel(
                    MouseWheelUnit::Point,
                    vec2(0., -1.25),
                    Modifiers::NONE,
                )],
                vec2(0., -1.25),
            ),
            (vec![], Vec2::ZERO),
            (vec![], Vec2::ZERO),
        ] {
            drop(ctx.run(
                RawInput {
                    events: events.clone(),
                    ..Default::default()
                },
                |ctx| {
                    ctx.input(|input| {
                        assert_eq!(input.events, events);
                        assert_eq!(input.raw.events, events);
                        assert_eq!(input.raw_scroll_delta, expected);
                        assert_eq!(input.smooth_scroll_delta, expected);
                    });
                },
            ));
        }
    }

    #[test]
    fn line_scroll_and_command_zoom_remain_native() {
        for event in [
            wheel(MouseWheelUnit::Line, vec2(0., 3.), Modifiers::NONE),
            wheel(MouseWheelUnit::Point, vec2(10., 46.), Modifiers::COMMAND),
        ] {
            let samples = |enable: bool| {
                let ctx = Context::default();
                if enable {
                    install(&ctx);
                }
                let mut output = vec![];
                for i in 0..4 {
                    drop(ctx.run(
                        RawInput {
                            events: (i == 0).then(|| event.clone()).into_iter().collect(),
                            ..Default::default()
                        },
                        |ctx| {
                            output.push(ctx.input(|i| {
                                (i.raw_scroll_delta, i.smooth_scroll_delta, i.zoom_delta())
                            }));
                        },
                    ));
                }
                output
            };
            assert_eq!(samples(true), samples(false));
        }
    }

    #[test]
    fn wheel_at_five_million_rows_keeps_subpixel_displacements_in_the_same_pass() {
        let ctx = Context::default();
        install(&ctx);
        let mut samples = vec![];
        let start = 125_000_000.75;
        for (frame, delta) in [0., -0.5, -2., -320., 240., 0.].into_iter().enumerate() {
            let events = vec![
                Event::PointerMoved(egui::pos2(80., 120.)),
                wheel(MouseWheelUnit::Point, vec2(0., delta), Modifiers::NONE),
            ];
            drop(ctx.run(
                RawInput {
                    events,
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 380.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let id = Id::new("precise-test");
                        let rows = crate::components::show_virtual_rows(
                            egui::ScrollArea::vertical().id_salt(id),
                            ui,
                            id,
                            26.,
                            5_000_000,
                            (frame == 0).then_some(start),
                            |ui, range| {
                                assert!(range.len() <= 17);
                                (range.start, ui.cursor().top())
                            },
                        );
                        let (first, y) = rows.inner;
                        let shown = first as f64 * 26. + f64::from(rows.inner_rect.top() - y);
                        assert!(
                            (shown - rows.offset).abs() < 0.01,
                            "frame {frame} shown {shown}, stored {}",
                            rows.offset
                        );
                        samples.push(rows.offset - start);
                    });
                },
            ));
        }
        assert_eq!(samples, [0., 0.5, 2.5, 322.5, 82.5, 82.5]);
    }

    #[test]
    fn dragging_and_reversing_the_scrollbar_paints_its_current_rows_once() {
        let ctx = Context::default();
        install(&ctx);
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let mut frame = 0;
        let mut tick = |events: Vec<Event>| {
            let mut result = (Rect::NOTHING, 0.);
            frame += 1;
            drop(ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(500., 480.))),
                    time: Some(f64::from(frame) / 120.),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let id = Id::new("thumb-drag");
                        let mut calls = 0;
                        let out = crate::components::show_virtual_rows(
                            egui::ScrollArea::vertical()
                                .id_salt(id)
                                .auto_shrink([false, false]),
                            ui,
                            id,
                            26.,
                            5_000_000,
                            None,
                            |ui, range| {
                                calls += 1;
                                assert!(range.len() < 23);
                                (range.start, ui.cursor().top())
                            },
                        );
                        let (row, y) = out.inner;
                        let shown = row as f64 * 26. + f64::from(out.inner_rect.top() - y);
                        assert_eq!(calls, 1);
                        assert!(
                            (shown - out.offset).abs() < 0.01,
                            "frame {frame} painted {shown}, scrollbar {}",
                            out.offset
                        );
                        result = (out.inner_rect, out.offset);
                    });
                },
            ));
            result
        };
        let (rect, _) = tick(vec![]);
        let p = |d| Pos2::new(rect.right() - 3., rect.top() + 7. + d);
        let button = |pos, pressed| Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: Modifiers::NONE,
        };
        for _ in 0..30 {
            tick(vec![Event::PointerMoved(p(0.))]);
        }
        tick(vec![button(p(0.), true)]);
        let mut offsets = vec![];
        for y in [30., 180., 402., 320., 118., 40.] {
            offsets.push(tick(vec![Event::PointerMoved(p(y))]).1);
        }
        let (_, end) = tick(vec![button(p(40.), false)]);
        assert!(offsets[2] > 100_000_000. && offsets[3] < offsets[2] && end < offsets[4]);
        assert!((tick(vec![]).1 - end).abs() < 0.01);
    }

    #[test]
    fn last_row_stays_flush_after_overscroll_and_viewport_resize() {
        let ctx = Context::default();
        install(&ctx);
        let count = 5_000_003;
        let total = count as f64 * 26.;
        for (frame, (height, delta, expected_gap)) in [
            (381., 0., 0.),
            (381., 1., 1.),
            (381., -64., 0.),
            (474., 0., 0.),
            (474., 0.5, 0.5),
            (474., -84., 0.),
        ]
        .into_iter()
        .enumerate()
        {
            let events = vec![
                Event::PointerMoved(egui::pos2(100., 135.)),
                wheel(MouseWheelUnit::Point, vec2(0., delta), Modifiers::NONE),
            ];
            drop(ctx.run(RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO,vec2(600.,height))),events,..Default::default()},|ctx|{
                egui::CentralPanel::default().show(ctx,|ui|{
                    ui.spacing_mut().item_spacing.y=0.;
                    let id=Id::new("bottom");
                    let out=crate::components::show_virtual_rows(
                        egui::ScrollArea::vertical().id_salt(id).auto_shrink([false,false]),ui,id,26.,count,(frame==0).then_some(total),
                        |ui,range| {
                            assert_eq!(range.end,count);
                            ui.cursor().top()+range.len() as f32 *26.
                        }
                    );
                    let discrepancy=out.inner-out.inner_rect.bottom();
                    assert!((discrepancy-expected_gap).abs()<0.01,"bottom discrepancy on frame {frame}: {discrepancy}, expected {expected_gap}");
                    assert!((total - out.offset - f64::from(out.inner_rect.height()+expected_gap)).abs()<0.01);
                });
            }));
        }
    }

    #[test]
    fn thumb_can_be_grabbed_from_the_end_over_clickable_content() {
        let ctx = Context::default();
        install(&ctx);
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let mut frame = 0;
        let mut tick = |events: Vec<Event>| {
            frame += 1;
            let mut result = (Rect::NOTHING, 0.);
            drop(ctx.run(
                RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(480., 381.))),
                    events,
                    time: Some(f64::from(frame) / 120.),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.;
                        let id = Id::new("reverse-bottom");
                        let out = crate::components::show_virtual_rows(
                            egui::ScrollArea::vertical()
                                .id_salt(id)
                                .auto_shrink([false, false]),
                            ui,
                            id,
                            26.,
                            5_000_003,
                            (frame == 1).then_some(130_000_078.),
                            |ui, _| {
                                let r = ui.allocate_response(
                                    ui.available_size(),
                                    egui::Sense::click_and_drag(),
                                );
                                assert!(!r.dragged() && !r.clicked(), "row stole thumb on {frame}");
                            },
                        );
                        result = (out.inner_rect, out.offset);
                    });
                },
            ));
            result
        };
        let (rect, at_end) = tick(vec![]);
        let start = rect.right_bottom() - vec2(3., 8.);
        for _ in 0..40 {
            tick(vec![Event::PointerMoved(start)]);
        }
        tick(vec![Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        let (_, moved) = tick(vec![Event::PointerMoved(start - vec2(0., 155.))]);
        assert!(moved < at_end * 0.8, "{at_end} -> {moved}");
    }
}
