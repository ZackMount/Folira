//! A compact editor for a set of distinct values, with a stable input caret.
use super::{
    Icon,
    fields::{field_focus, popup_items},
    icon,
    inputs::record_text_input,
    keyboard_focus_visible, tooltip,
};
use crate::{
    motion::{Presence, ScalarTrack},
    text,
    tokens::{self, Radius, Space, TextRole, mix, palette},
};
use egui::{
    Align, Context, Id, Key, Modifiers, Popup, Rect, Response, Sense, StrokeKind, Ui, pos2, vec2,
};
use std::sync::Arc;

const INSET: f32 = 4.;
const PAD: f32 = 6.;
const ICON_AREA: f32 = 18.;
const MIN_EDIT: f32 = 44.;
const GAP: f32 = 2.;
const CARET_WIDTH: f32 = MIN_EDIT + INSET - PAD - GAP;
const MIN_TOKEN: f32 = PAD + ICON_AREA + 6.;
const CORNER: f32 = Radius::CONTROL - 3.;

#[derive(Clone)]
struct Item {
    index: Option<usize>,
    label: Arc<str>,
    width: f32,
    abbreviated: bool,
}

#[derive(Clone, Default)]
struct Layout {
    width: f32,
    height: f32,
    items: Vec<Item>,
    more_width: f32,
    more_label: String,
}
struct Plan {
    visible: usize,
    live: Layout,
}

fn value_id(field: Id, label: &str) -> Id {
    field.with(("value", label))
}

fn measured(ctx: &Context, text: &str) -> f32 {
    text::measure_line(ctx, text, TextRole::Body, false)
        .width_pt
        .ceil()
}

impl Plan {
    fn for_field(ctx: &Context, r: Rect, values: &[String]) -> Self {
        // The last slot is reserved for typing even when labels fill the field.
        let budget = (r.width() - 2. * INSET - MIN_EDIT).max(0.);
        let mut remaining = budget;
        let mut live = Layout {
            width: r.width(),
            height: r.height(),
            items: vec![],
            more_width: 0.,
            more_label: String::new(),
        };
        for value in values {
            let desired = (measured(ctx, value) + PAD + ICON_AREA).max(MIN_TOKEN);
            let w = desired.min((budget - Space::XS).max(0.));
            if w + Space::XS > remaining || w < MIN_TOKEN {
                break;
            }
            live.items.push(Item {
                index: Some(live.items.len()),
                label: Arc::from(value.as_str()),
                width: w,
                abbreviated: desired > w,
            });
            remaining -= w + Space::XS;
        }
        let (label, overflow) = loop {
            let more = values.len() - live.items.len();
            if more == 0 {
                break (String::new(), 0.);
            }
            let label = format!("+{more}");
            let width = measured(ctx, &label) + 24.;
            if width + Space::XS <= remaining || live.items.is_empty() {
                break (label, width);
            }
            let space_for_first = budget - width - 2. * Space::XS;
            if let [only] = live.items.as_mut_slice()
                && space_for_first >= MIN_TOKEN
            {
                only.width = space_for_first;
                only.abbreviated = true;
                break (label, width);
            }
            let item = live.items.pop().expect("visible value");
            remaining += item.width + Space::XS;
        };
        live.more_width = overflow;
        live.more_label = label;
        Self {
            visible: live.items.len(),
            live,
        }
    }
    fn reconcile(&mut self, old: Option<Layout>) -> bool {
        let Some(old) = old else {
            return false;
        };
        if (old.width - self.live.width).abs() > 0.5 || (old.height - self.live.height).abs() > 0.5
        {
            return false;
        }
        if self.live.more_width == 0. {
            self.live.more_width = old.more_width;
            self.live.more_label = old.more_label;
        }
        super::slots::keep_exits(
            &mut self.live.items,
            old.items,
            |item| Id::new(&item.label),
            |item| item.index = None,
        );
        true
    }
}

fn show_item(ui: &mut Ui, rect: Rect, id: Id, item: &Item, interactive: bool) -> bool {
    if rect.width() < 1. {
        return false;
    }
    let p = palette(ui.ctx());
    let res = ui.interact(
        rect,
        id,
        if interactive {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    // Keep the glyph layout independent of the animated slot width.
    // Re-laying it every frame would briefly replace short labels with an ellipsis.
    let label_bounds = Rect::from_min_size(rect.min, vec2(item.width, rect.height()));
    let close_rect = Rect::from_min_max(
        pos2(label_bounds.right() - ICON_AREA, label_bounds.top()),
        label_bounds.max,
    );
    let over_close =
        interactive && res.hovered() && res.hover_pos().is_some_and(|p| close_rect.contains(p));
    let close_hover = ScalarTrack::hover(ui.ctx(), id.with("x"), over_close);
    let has_focus = interactive && res.has_focus() && keyboard_focus_visible(ui.ctx());
    let fill = if p.dark {
        mix(p.crust, p.text, 0.14)
    } else {
        p.base
    };
    let paint = ui.painter().with_clip_rect(rect);
    paint.rect(
        rect,
        CORNER,
        fill,
        (0.6, mix(fill, p.text, 0.16)),
        StrokeKind::Inside,
    );
    let label_box = Rect::from_min_max(
        rect.min + vec2(PAD, 0.),
        pos2(label_bounds.right() - ICON_AREA, label_bounds.bottom()),
    );
    if label_box.width() > 0. {
        let ink = paint.with_clip_rect(label_box);
        let draw = if item.abbreviated {
            text::paint_truncated
        } else {
            text::paint_line
        };
        draw(
            &ink,
            label_box,
            Align::Min,
            &item.label,
            TextRole::Body,
            false,
            p.text,
        );
        icon(
            &paint,
            Rect::from_center_size(close_rect.center(), vec2(10., 10.)),
            Icon::Close,
            mix(p.overlay, p.text, close_hover),
        );
    }
    if !interactive {
        return false;
    }
    if has_focus {
        ui.painter()
            .rect_stroke(rect, CORNER, (1.5, p.accent[0]), StrokeKind::Inside);
        if res.gained_focus() {
            res.scroll_to_me(None);
        }
    }
    let delete = has_focus
        && ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Delete)
                || i.consume_key(Modifiers::NONE, Key::Backspace)
        });
    let clicked = res.clicked()
        && res
            .interact_pointer_pos()
            .is_none_or(|p| close_rect.contains(p));
    if res.clicked() && !clicked {
        res.request_focus();
    }
    let res = res.on_hover_cursor(if over_close {
        egui::CursorIcon::PointingHand
    } else {
        egui::CursorIcon::Default
    });
    if item.abbreviated {
        tooltip(res, item.label.as_ref());
    }
    clicked || delete
}

fn overflow_menu(
    ui: &mut Ui,
    field: Id,
    r: Rect,
    plan: &Plan,
    frame: crate::motion::PresenceFrame,
    values: &[String],
) -> Option<usize> {
    let p = palette(ui.ctx());
    let width = plan.live.more_width * frame.progress;
    let slot = Rect::from_min_max(
        pos2(r.right() - INSET - width, r.top() + 3.),
        pos2(r.right() - INSET, r.bottom() - 3.),
    );
    let button = Rect::from_min_size(slot.min, vec2(plan.live.more_width, slot.height()));
    let active = values.len() > plan.visible && frame.progress >= 0.999;
    let res = ui.interact(
        slot,
        field.with("more"),
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let popup = Popup::default_response_id(&res);
    let open = Popup::is_id_open(ui.ctx(), popup);
    if open && !active {
        Popup::close_id(ui.ctx(), popup);
    }
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("hover"), open || res.hovered());
    let bg = mix(p.crust, p.text, 0.04 + hover * 0.07);
    super::slots::tag(ui, slot, frame, |ui| {
        let paint = ui.painter_at(slot);
        paint.rect_filled(button, CORNER, bg);
        let label = Rect::from_min_max(
            button.min + vec2(Space::XS, 0.),
            pos2(button.right() - 16., button.bottom()),
        );
        text::paint_line(
            &paint,
            label,
            Align::Center,
            &plan.live.more_label,
            TextRole::Body,
            false,
            p.text,
        );
        super::rotated_icon_on(
            &paint,
            res.id.with("chevron"),
            Rect::from_center_size(button.right_center() - vec2(9., 0.), vec2(12., 12.)),
            open,
            Icon::ChevronDown,
            p.subtext,
            std::f32::consts::PI,
        );
    });
    if !active {
        return None;
    }
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    field_focus(ui, &res);
    if !res.clicked() && !open {
        return None;
    }
    let menu: Vec<_> = values
        .iter()
        .enumerate()
        .skip(plan.visible)
        .map(|(i, v)| (i, v.as_str(), None))
        .collect();
    popup_items(ui, &res, &menu, false, Some(Icon::Close))
}

fn editor(ui: &mut Ui, id: Id, r: Rect, area: Rect, hint: &str, pending: &mut String) -> Response {
    let role = TextRole::Body;
    let mut edit = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(area)
            .layout(egui::Layout::left_to_right(Align::Center)),
    );
    edit.set_clip_rect(area.intersect(ui.clip_rect()));
    edit.spacing_mut().interact_size.y = area.height();
    edit.spacing_mut().text_edit_width = area.width();
    let hint = if text::measure_line(ui.ctx(), hint, role, false).width_pt <= area.width() {
        hint
    } else {
        ""
    };
    crate::fonts::request_input_glyphs(
        ui.ctx(),
        if pending.is_empty() {
            hint
        } else {
            pending.as_str()
        },
    );
    let response = edit.add(
        egui::TextEdit::singleline(pending)
            .id(id)
            .font(role.id(ui.ctx()))
            .frame(false)
            .margin(egui::Margin::symmetric(0, 4))
            .clip_text(true)
            .hint_text(hint)
            .desired_width(area.width()),
    );
    record_text_input(ui.ctx(), id, r);
    response
}

/// Show a single input for committed values and pending text. Values must be
/// unique. The owner interprets separators and handles the removal result.
pub fn token_input(
    ui: &mut Ui,
    id: Id,
    values: &[String],
    pending: &mut String,
    hint: &str,
) -> (Response, Option<usize>) {
    let p = palette(ui.ctx());
    let field = ui.make_persistent_id(id.with("field"));
    let input_id = field.with("input");
    let h = (text::line_height(ui.ctx(), TextRole::Body, false).ceil() + 10.).max(tokens::BUTTON);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let editing = ui.memory(|m| m.has_focus(input_id));
    let focus = ScalarTrack::hover(ui.ctx(), field.with("focus"), editing);
    ui.painter().rect(
        r,
        Radius::CONTROL,
        p.crust,
        (1. + focus * 0.5, mix(p.surface1, p.accent[0], focus)),
        StrokeKind::Inside,
    );
    let mut plan = Plan::for_field(ui.ctx(), r, values);
    let animate = plan.reconcile(ui.data_mut(|d| d.remove_temp::<Layout>(field)));
    // The overflow button and the values that make room for it move together.
    let more = Presence::section(
        ui.ctx(),
        field.with("overflow"),
        plan.visible < values.len(),
        animate,
    );
    if !more.alive {
        plan.live.more_width = 0.;
        plan.live.more_label.clear();
    }
    let overflow = plan.live.more_width * more.progress;
    let right = r.right() - PAD - overflow;
    let mut left = r.left() + INSET;
    let mut removal = None;
    let mut live_ids = vec![None; plan.visible];
    plan.live.items.retain(|item| {
        let key = value_id(field, &item.label);
        let index = item.index;
        let frame = Presence::section(ui.ctx(), key.with("slot"), index.is_some(), animate);
        if !frame.alive {
            return false;
        }
        // On an interrupted paste the incoming and outgoing sets can coexist.
        // Never let an outgoing value occupy the text edit or its hit region.
        let width = (item.width * frame.progress).min((right - CARET_WIDTH - GAP - left).max(0.));
        let interactive = index.is_some()
            && ui.is_enabled()
            && width + 0.5 >= item.width
            && frame.opacity >= 0.999;
        if let Some(i) = index
            && interactive
        {
            live_ids[i] = Some(key);
        }
        let rect = Rect::from_min_size(pos2(left, r.top() + 3.), vec2(width, h - 6.));
        if super::slots::tag(ui, rect, frame, |ui| {
            show_item(ui, rect, key, item, interactive)
        }) {
            removal = index;
        }
        left += (item.width + Space::XS) * frame.progress;
        true
    });
    let start = (left + GAP).min(right - CARET_WIDTH);
    let area = Rect::from_min_max(pos2(start, r.top()), pos2(right, r.bottom()));
    if editing
        && pending.is_empty()
        && !ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Ime(_))))
        && let Some(Some(last)) = live_ids.last()
        && ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::Backspace)
                || i.consume_key(Modifiers::NONE, Key::ArrowLeft)
        })
    {
        super::set_keyboard_focus_visible(ui.ctx(), true);
        ui.memory_mut(|m| m.request_focus(*last));
    }
    let edit = editor(ui, input_id, r, area, hint, pending);
    if more.alive
        && let Some(k) = overflow_menu(ui, field, r, &plan, more, values)
    {
        removal = Some(k);
    }
    if let Some(k) = removal {
        let next = if keyboard_focus_visible(ui.ctx()) {
            live_ids.get(k + 1).copied().flatten().or_else(|| {
                k.checked_sub(1)
                    .and_then(|prev| live_ids.get(prev))
                    .copied()
                    .flatten()
            })
        } else {
            None
        };
        ui.memory_mut(|m| m.request_focus(next.unwrap_or(input_id)));
    }
    ui.data_mut(|d| d.insert_temp(field, plan.live));
    (edit, removal)
}

#[cfg(test)]
mod tests;
