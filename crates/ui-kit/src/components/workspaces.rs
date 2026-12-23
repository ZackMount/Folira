//! The visible span, hit targets and scroll bounds all use this frame's
//! occupied widths. A disappearing control owns no input or live model index.
use super::{edge_fade, ink, slots};
use crate::{
    layers,
    motion::{DurationPreset, Easing, Presence, PresenceFrame, ScalarTrack},
    text,
    tokens::{self, FOCUS_RING_BLEED, TextRole, look, mix, palette},
};
use egui::{Align, Context, Id, Layout, Rect, Response, Sense, Ui, UiBuilder, pos2, vec2};

#[derive(Clone)]
struct Slot {
    id: Id,
    index: usize,
    label: String,
    selected: bool,
    live: bool,
    occupied: f32,
}

#[derive(Default, Clone)]
struct Strip {
    slots: Vec<Slot>,
    selection: Option<Id>,
    reveal: bool,
    viewport: f32,
    offset: f32,
}

struct Face {
    number: String,
    number_width: f32,
    emphasis: f32,
    width: f32,
}

#[must_use]
pub fn workspace_pill_height(ctx: &Context) -> f32 {
    (text::line_height(ctx, TextRole::Body, true).ceil() + 6.).max(tokens::BUTTON)
}

impl Face {
    fn transition(ctx: &Context, key: Id, initial: f32, target: f32) -> f32 {
        if look(ctx).motion.pages.reveals {
            ScalarTrack::sample_from(
                ctx,
                key,
                initial,
                target,
                DurationPreset::Smooth,
                Easing::EaseOutQuint,
            )
        } else {
            ScalarTrack::snap(ctx, key, target)
        }
    }

    fn new(ctx: &Context, id: Id, index: usize, label: &str, selected: bool, height: f32) -> Self {
        let value = f32::from(selected);
        let emphasis = Self::transition(ctx, id.with("emphasis"), value, value);
        let number = (index + 1).to_string();
        let number_width = (text::measure_line(ctx, &number, TextRole::Mono, true)
            .width_pt
            .ceil()
            + 10.)
            .max(height);
        let width = if selected {
            number_width
                + text::measure_line(ctx, label, TextRole::Body, true)
                    .width_pt
                    .ceil()
                + 10.
        } else {
            number_width
        };
        Self {
            number,
            number_width,
            emphasis,
            width,
        }
    }

    fn draw(&self, ui: &mut Ui, label: &str, selected: bool, width: f32, h: f32) -> Response {
        let (rect, res) = ui.allocate_exact_size(vec2(width, h), Sense::click());
        let p = palette(ui.ctx());
        let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), res.hovered());
        let pill = Rect::from_center_size(rect.center(), vec2(rect.width(), h.min(rect.width())));
        let paint = ui.painter_at(pill);
        let progress = self.emphasis;
        let fill = mix(mix(p.surface0, p.surface1, hover), p.accent[0], progress);
        paint.rect_filled(pill, pill.height() * 0.5, fill);
        let fg = mix(p.subtext, p.on_accent, progress);
        let mut number = rect;
        number.set_width((self.number_width - 4. * progress).min(rect.width()));
        ink(
            &paint,
            number,
            Align::Center,
            &self.number,
            TextRole::Mono,
            selected,
            fg,
        );
        if progress > 0.01 && rect.right() > number.right() + 10. {
            let mut name = rect;
            name.min.x = number.right() + 2.;
            name.max.x -= 8.;
            let name_paint = paint.with_clip_rect(name.expand2(vec2(1., 0.)));
            ink(
                &name_paint,
                name,
                Align::Min,
                label,
                TextRole::Body,
                true,
                fg.gamma_multiply(progress),
            );
            if !selected || width < self.width - 0.5 {
                let fade = rect.shrink2(vec2(8., 2.));
                let opacity = if selected { 1. - progress } else { progress };
                edge_fade(&name_paint, fade, false, true, fill.gamma_multiply(opacity));
            }
        }
        res
    }
}

pub fn workspace_pill(ui: &mut Ui, index: usize, label: &str, selected: bool) -> Response {
    let height = workspace_pill_height(ui.ctx());
    let key = ui.id().with(index);
    let face = Face::new(ui.ctx(), key, index, label, selected, height);
    let width = Face::transition(ui.ctx(), key.with("width"), face.width, face.width);
    face.draw(ui, label, selected, width, height)
}

struct Cell {
    presence: PresenceFrame,
    face: Face,
    left: f32,
    width: f32,
}

impl Strip {
    fn layout(
        &mut self,
        ui: &Ui,
        items: &[(u64, String)],
        selected: usize,
        h: f32,
    ) -> (Vec<Cell>, f32, Option<(f32, f32)>) {
        let ctx = ui.ctx();
        let gap = ui.spacing().item_spacing.x;
        let id = ui.make_persistent_id("pills");
        let first = self.slots.is_empty();
        if !self
            .slots
            .iter()
            .filter(|s| s.live)
            .map(|s| s.id)
            .eq(items.iter().map(|(k, _)| id.with(k)))
        {
            let before = std::mem::take(&mut self.slots);
            // Reverse at the last painted position. Sampling the previous
            // endpoint at the new frame time adds a spurious step on reversal.
            for s in &before {
                ScalarTrack::set(ctx, s.id.with("width"), s.occupied);
            }
            self.slots = items
                .iter()
                .enumerate()
                .map(|(index, (key, name))| Slot {
                    id: id.with(key),
                    index,
                    label: name.clone(),
                    selected: index == selected,
                    live: true,
                    occupied: 0.,
                })
                .collect();
            slots::keep_exits(&mut self.slots, before, |s| s.id, |s| s.live = false);
            self.reveal = true;
        }
        let mut left = 0.;
        let mut span = None;
        let mut cells = Vec::with_capacity(self.slots.len());
        let mut moving = false;
        self.slots.retain_mut(|slot| {
            if slot.live {
                slot.selected = slot.index == selected;
                slot.label.clone_from(&items[slot.index].1);
            }
            let presence = Presence::section(ctx, slot.id.with("presence"), slot.live, !first);
            let face = Face::new(ctx, slot.id, slot.index, &slot.label, slot.selected, h);
            let target = if slot.live { face.width + gap } else { 0. };
            let occupied = Face::transition(
                ctx,
                slot.id.with("width"),
                if first { target } else { 0. },
                target,
            );
            slot.occupied = occupied;
            if !presence.alive && occupied < 0.01 {
                ScalarTrack::forget(ctx, slot.id.with("emphasis"));
                ScalarTrack::forget(ctx, slot.id.with("width"));
                return false;
            }
            moving |= (occupied - target).abs() > 0.01;
            // Reserve the trailing gap exactly once even when the width and
            // appearance tracks are at different points in their animation.
            let width = (occupied - gap).max(0.);
            if slot.live && slot.selected {
                span = Some((left, left + width));
                self.reveal |= self.selection != Some(slot.id);
                self.selection = Some(slot.id);
            }
            cells.push(Cell {
                presence,
                face,
                left,
                width,
            });
            left += occupied;
            true
        });
        let reveal = self.reveal.then_some(span).flatten();
        self.reveal &= moving;
        (cells, (left - gap).max(h), reveal)
    }
}

fn offset(ui: &Ui, current: f32, bounds: Rect, total: f32, reveal: Option<(f32, f32)>) -> f32 {
    let width = bounds.width();
    if total <= width {
        return 0.;
    }
    let delta =
        if ui.is_enabled() && ui.rect_contains_pointer(bounds) && ui.ctx().dragged_id().is_none() {
            ui.input_mut(|i| {
                // The strip owns a single axis, including vertical mouse wheels.
                let scroll = std::mem::take(&mut i.smooth_scroll_delta);
                if scroll.x.abs() > 0.1 {
                    -scroll.x
                } else {
                    -scroll.y
                }
            })
        } else {
            0.
        };
    let pad = 18.;
    let target = if delta.abs() > 0.1 {
        current + delta
    } else if let Some((a, b)) = reveal {
        if a < current + pad || b - a + 2. * pad > width {
            a - pad
        } else if b > current + width - pad {
            b - width + pad
        } else {
            current
        }
    } else {
        current
    };
    target.clamp(0., (total - width).max(0.))
}

pub fn workspace_strip(
    ui: &mut Ui,
    width: f32,
    items: &[(u64, String)],
    selected: usize,
    mut interact: impl FnMut(usize, Response),
) -> Rect {
    let key = ui.make_persistent_id("workspace-strip");
    let mut state = ui.data_mut(|d| std::mem::take(d.get_temp_mut_or_default::<Strip>(key)));
    let height = workspace_pill_height(ui.ctx());
    let available = width.floor().max(1.);
    state.reveal |= (state.viewport - available).abs() > 0.5;
    state.viewport = available;
    let (cells, total, reveal) = state.layout(ui, items, selected, height);
    let rect = Rect::from_min_size(
        pos2(
            ui.cursor().left().round(),
            (ui.max_rect().center().y - height * 0.5).round(),
        ),
        vec2(total.min(available), height),
    );
    let mut strip = ui.new_child(
        UiBuilder::new()
            .id_salt(key)
            .max_rect(rect)
            .layout(Layout::left_to_right(Align::Center)),
    );
    let halo = FOCUS_RING_BLEED.min(ui.spacing().item_spacing.x * 0.5);
    let bleed = if total > available { 0. } else { halo };
    strip.style_mut().visuals.clip_rect_margin = bleed;
    strip.set_clip_rect(
        rect.expand2(vec2(bleed, FOCUS_RING_BLEED))
            .intersect(ui.clip_rect()),
    );
    let scroll = key.with("scroll");
    let x = offset(&strip, state.offset, rect, total, reveal);
    let shown = egui::ScrollArea::horizontal()
        .id_salt(scroll)
        .auto_shrink([false, false])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .horizontal_scroll_offset(x)
        .show(&mut strip, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
            for (s, mut c) in state.slots.iter().zip(cells) {
                if c.width < 0.5 || !c.presence.alive {
                    continue;
                }
                let bounds = Rect::from_min_size(row.min + vec2(c.left, 0.), vec2(c.width, height));
                if !ui.is_rect_visible(bounds) {
                    continue;
                }
                let mut cell = ui.new_child(
                    UiBuilder::new()
                        .id(s.id)
                        .max_rect(bounds)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                if !s.live || c.presence.progress < 0.999 {
                    layers::freeze(&mut cell);
                }
                // Keep the blur inside the available gutter, outside the pill's
                // rounded outline. A tight clip cuts the halo into a rectangle.
                c.presence.blur_radius = c.presence.blur_radius.min(halo * 0.5);
                let button = slots::tag(&mut cell, bounds.expand(halo), c.presence, |ui| {
                    c.face.draw(ui, &s.label, s.selected, c.width, height)
                });
                if s.live && cell.is_enabled() {
                    interact(s.index, button);
                }
            }
        });
    state.offset = shown.state.offset.x;
    ui.advance_cursor_after_rect(rect);
    if total > available {
        edge_fade(
            ui.painter(),
            rect.expand2(vec2(0., 2.)),
            x > 1.,
            x + available < total - 1.,
            palette(ui.ctx()).base,
        );
    }
    ui.data_mut(|d| d.insert_temp(key, state));
    rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Look, Palette, apply};
    use egui::{CentralPanel, Pos2, RawInput};

    fn tick(
        ctx: &Context,
        time: f64,
        width: f32,
        ids: &[u64],
        selected: usize,
    ) -> (Rect, Vec<(u64, Rect)>) {
        let items: Vec<_> = ids.iter().map(|&id| (id, format!("布局 {id}"))).collect();
        let mut pills = vec![];
        let mut strip = Rect::NOTHING;
        drop(ctx.run(
            RawInput {
                time: Some(time),
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(820., 80.))),
                ..RawInput::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        pills.clear();
                        strip = workspace_strip(ui, width, &items, selected, |i, res| {
                            pills.push((items[i].0, res.rect));
                        });
                    });
                });
            },
        ));
        (strip, pills)
    }
    #[test]
    fn adding_removing_and_reversing_never_scroll_a_strip_that_fits() {
        for (reduced, reveals) in [(true, true), (false, false), (false, true)] {
            let ctx = Context::default();
            let mut look = Look {
                reduce_motion: reduced,
                ..Look::default()
            };
            look.motion.pages.reveals = reveals;
            apply(&ctx, look, Palette::new(false, look.accent));
            let mut ids = vec![1, 2, 3, 4];
            let (initial, positions) = tick(&ctx, 0., 740., &ids, 3);
            let mut last = initial.width();
            let mut time = 1.;
            for &(add, n) in &[(true, 72), (false, 72), (true, 5), (false, 72)] {
                if add {
                    ids.push(5);
                } else {
                    ids.pop();
                }
                let mut intermediate = false;
                for _ in 0..n {
                    time += 1. / 160.;
                    let (strip, pills) = tick(&ctx, time, 740., &ids, ids.len() - 1);
                    assert_eq!(
                        &pills[..3],
                        &positions[..3],
                        "unaffected buttons shifted at {time}"
                    );
                    assert_eq!(strip.left().to_bits(), initial.left().to_bits());
                    if add {
                        assert!(strip.width() >= last - 0.01);
                    } else {
                        assert!(
                            strip.width() <= last + 0.01,
                            "n={n} t={time} reduced={reduced} {last}->{}",
                            strip.width()
                        );
                    }
                    intermediate |= strip.width() > initial.width() + 0.1
                        && strip.width() < initial.width() + 25.;
                    last = strip.width();
                }
                if n == 72 && add {
                    assert_eq!(intermediate, !reduced && reveals);
                }
                if !add {
                    assert!((last - initial.width()).abs() < 0.5);
                }
            }
        }
    }

    #[test]
    fn overflow_keeps_selected_item_in_view_and_resets_when_all_fit() {
        let ctx = Context::default();
        let look = Look::default();
        apply(&ctx, look, Palette::new(false, look.accent));

        let mut time = 0.;
        for n in [9, 10, 11, 12, 10, 9, 3] {
            let ids: Vec<_> = (1..=n).collect();
            let mut last = Rect::NOTHING;
            let mut strip = Rect::NOTHING;
            for _ in 0..88 {
                time += 1. / 120.;
                let (area, pills) = tick(&ctx, time, 245., &ids, ids.len() - 1);
                strip = area;
                if let Some((_, r)) = pills.iter().find(|(id, _)| *id == n) {
                    last = *r;
                }
            }
            assert!(
                last.is_positive() && strip.expand(0.5).contains_rect(last),
                "{n} {strip:?} {last:?}"
            );
        }
        let (rect, pills) = tick(&ctx, 8., 245., &[1, 2, 3], 2);
        assert!((rect.left() - pills[0].1.left()).abs() < 0.1);
        assert_eq!(pills.len(), 3);
    }
}
