//! Compact editors used in forms with aligned columns.
use super::{
    Icon, MenuItemSpec, TextInputSpec, animated_inline, buttons, icon_button,
    keyboard_focus_visible, menu_item, paint_focus_ring_if, text_input,
};
use crate::{
    layers,
    tokens::{self, Radius, Space},
};
use chrono::{Datelike, Days, Months, NaiveDate};
use egui::{Id, Key, Modifiers, Popup, Response, Ui, emath::RectAlign, vec2};

/// Reserve the host's content area for menus, excluding native window
/// controls even when the trigger is nested inside a short scroller.
pub fn begin_field_menus(ui: &Ui) {
    let id = Id::new(("field-menu-content", ui.ctx().viewport_id()));
    let bounds = ui.available_rect_before_wrap();
    ui.ctx().data_mut(|d| d.insert_temp(id, bounds));
}

fn menu_bounds(ctx: &egui::Context) -> egui::Rect {
    let id = Id::new(("field-menu-content", ctx.viewport_id()));
    ctx.data(|d| d.get_temp::<egui::Rect>(id))
        .unwrap_or_else(|| ctx.content_rect())
}

fn menu_anchor(bounds: egui::Rect, button: egui::Rect, width: f32) -> (RectAlign, f32) {
    let above = button.top() - bounds.top();
    let below = bounds.bottom() - button.bottom();
    let end = button.left() + width + 16. > bounds.right();
    let alignment = match (above > below, end) {
        (true, false) => RectAlign::TOP_START,
        (true, true) => RectAlign::TOP_END,
        (false, false) => RectAlign::BOTTOM_START,
        (false, true) => RectAlign::BOTTOM_END,
    };
    (alignment, above.max(below))
}

pub fn field_focus(ui: &Ui, response: &Response) {
    let focused =
        response.has_focus() && keyboard_focus_visible(ui.ctx()) && !Popup::is_any_open(ui.ctx());
    paint_focus_ring_if(ui, response.rect, Radius::CONTROL, focused);
    if focused && response.gained_focus() {
        response.scroll_to_me(None);
    }
}

/// Mark the full value control, including both endpoints of a range.
pub fn field_issue(ui: &Ui, response: &Response, invalid: bool) {
    let alpha = crate::motion::ScalarTrack::hover(ui.ctx(), response.id.with("issue"), invalid);
    if alpha > 0.01 {
        let color = tokens::palette(ui.ctx()).red.gamma_multiply(alpha);
        ui.painter().rect_stroke(
            response.rect.expand(1.),
            Radius::CONTROL + 1.,
            (1.5, color),
            egui::StrokeKind::Inside,
        );
    }
}

pub fn field_button(ui: &mut Ui, width: f32, icon: Option<Icon>, label: &str) -> Response {
    let width = width.max(tokens::BUTTON);
    let res = animated_inline(ui, ui.next_auto_id().with("field-choice"), label, |ui| {
        buttons::select_trigger(
            ui,
            label,
            icon.map(|icon| (icon, false)),
            false,
            width,
            width,
            None,
        )
    });
    field_focus(ui, &res);
    res
}

/// # Panics
/// The current selection must be a member of the supplied choices.
pub fn choice<T: Copy + Eq>(
    ui: &mut Ui,
    width: f32,
    selected: T,
    items: &[(T, &str)],
) -> Option<T> {
    choice_focused(ui, width, selected, items, false)
}

/// # Panics
/// The current selection must be a member of the supplied choices.
pub fn choice_focused<T: Copy + Eq>(
    ui: &mut Ui,
    width: f32,
    selected: T,
    items: &[(T, &str)],
    reveal: bool,
) -> Option<T> {
    let label = items
        .iter()
        .find(|(v, _)| *v == selected)
        .expect("selected choice")
        .1;
    let trigger = field_button(ui, width, None, label);
    if reveal && ui.is_enabled() && keyboard_focus_visible(ui.ctx()) {
        trigger.request_focus();
        ui.ctx().request_repaint();
    }
    if trigger.has_focus()
        && !Popup::is_any_open(ui.ctx())
        && ui.input_mut(|i| {
            i.consume_key(Modifiers::NONE, Key::ArrowDown)
                || i.consume_key(Modifiers::NONE, Key::ArrowUp)
        })
    {
        Popup::open_id(ui.ctx(), Popup::default_response_id(&trigger));
    }
    select_popup(
        ui,
        &trigger,
        Popup::default_response_id(&trigger),
        false,
        None,
        || {
            items
                .iter()
                .map(|&(v, label)| (v, label, Some(v == selected)))
                .collect()
        },
    )
    .0
}

fn navigate(ctx: &egui::Context, visible: bool, count: usize, cursor: &mut usize) -> (bool, bool) {
    let mut moved = false;
    let mut activate = false;
    if visible {
        ctx.input_mut(|i| {
            if i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                *cursor = (*cursor + 1) % count;
                moved = true;
            }
            if i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                *cursor = (*cursor + count - 1) % count;
                moved = true;
            }
            if i.consume_key(Modifiers::NONE, Key::Home) {
                *cursor = 0;
                moved = true;
            }
            if i.consume_key(Modifiers::NONE, Key::End) {
                *cursor = count - 1;
                moved = true;
            }
            activate = super::take_activation(i, &[Key::Enter, Key::Space]);
        });
    }

    if moved {
        super::set_keyboard_focus_visible(ctx, true);
    }
    (moved, activate)
}

/// The popup follows its trigger even as the form resizes. Selection stays
/// local until activation, so keyboard exploration does not mutate the field.
pub fn choice_popup<T: Copy>(
    ui: &mut Ui,
    button: &Response,
    items: &[(T, &str, Option<bool>)],
    multi: bool,
) -> Option<T> {
    popup_items(ui, button, items, multi, None)
}

pub(super) fn popup_items<T: Copy>(
    ui: &mut Ui,
    button: &Response,
    items: &[(T, &str, Option<bool>)],
    multi: bool,
    icon: Option<Icon>,
) -> Option<T> {
    let id = Popup::default_response_id(button);
    ChoiceMenu {
        id,
        multi,
        icon,
        divider: None,
    }
    .show(ui, button, items, false)
    .0
}

/// Single-choice menus opened by a toolbar or a panel's keyboard navigation.
/// Build labels only while open, including the opening pass.
pub fn select_popup<T: Copy, L: AsRef<str>>(
    ui: &mut Ui,
    button: &Response,
    id: Id,
    keyboard: bool,
    divider: Option<usize>,
    options: impl FnOnce() -> Vec<(T, L, Option<bool>)>,
) -> (Option<T>, Option<egui::Rect>) {
    if !keyboard && !button.clicked() && !Popup::is_id_open(ui.ctx(), id) {
        return (None, None);
    }
    ChoiceMenu {
        id,
        multi: false,
        icon: None,
        divider,
    }
    .show(ui, button, &options(), keyboard)
}

struct ChoiceMenu {
    id: Id,
    multi: bool,
    icon: Option<Icon>,
    divider: Option<usize>,
}

impl ChoiceMenu {
    fn width<T, L: AsRef<str>>(button: &Response, items: &[(T, L, Option<bool>)]) -> f32 {
        let ctx = &button.ctx;
        let limit = (ctx.content_rect().width() - 32.).clamp(120., 420.);
        if items.len() > super::MAX_MEASURED_LABELS {
            return limit;
        }
        items
            .iter()
            .map(|opt| {
                crate::text::measure_line(ctx, opt.1.as_ref(), tokens::TextRole::Body, false)
                    .width_pt
                    + 52.
            })
            .fold(button.rect.width().max(128.), f32::max)
            .min(limit)
    }

    fn rows<T: Copy, L: AsRef<str>>(
        &self,
        ui: &mut Ui,
        items: &[(T, L, Option<bool>)],
        cursor: &mut usize,
        scroll: bool,
        activate: bool,
    ) -> Option<T> {
        let mut result = None;
        let heights = (items.len() > super::MAX_MEASURED_LABELS)
            .then(|| [false, true].map(|selected| buttons::menu_row_height(ui.ctx(), selected)));
        for (i, &(value, ref label, checked)) in items.iter().enumerate() {
            if self.divider == Some(i) {
                super::menu_divider(ui);
            }
            // The cursor row must exist even outside the viewport
            // so Home / End can scroll to it and commit immediately.
            if let Some(heights) = heights
                && i != *cursor
            {
                let h = heights[usize::from(checked == Some(true))];
                let top = ui.cursor().top();
                if top + h < ui.clip_rect().top() || top > ui.clip_rect().bottom() {
                    ui.allocate_space(egui::vec2(ui.available_width(), h));
                    continue;
                }
            }
            let item = menu_item(
                ui,
                label.as_ref(),
                MenuItemSpec {
                    icon: self.icon,
                    checked,
                    ..Default::default()
                },
            );
            if item.hovered() && ui.input(|i| i.pointer.delta().length_sq() > 0.) {
                *cursor = i;
            }
            let keyboard = i == *cursor && keyboard_focus_visible(ui.ctx());
            paint_focus_ring_if(ui, item.rect, Radius::CONTROL, keyboard);
            if i == *cursor && scroll {
                ui.scroll_to_rect(item.rect.expand(tokens::FOCUS_RING_BLEED), None);
            }
            if item.clicked() || (activate && *cursor == i) {
                result = Some(value);
                if !self.multi {
                    ui.close();
                }
            }
        }
        result
    }

    fn show<T: Copy, L: AsRef<str>>(
        self,
        ui: &mut Ui,
        button: &Response,
        items: &[(T, L, Option<bool>)],
        keyboard: bool,
    ) -> (Option<T>, Option<egui::Rect>) {
        let id = self.id;
        let ctx = ui.ctx();
        let position = id.with("option");
        let visible = Popup::is_id_open(ctx, id);
        if items.is_empty() || !ui.is_enabled() || !button.enabled() {
            if visible {
                Popup::close_id(ctx, id);
                ctx.data_mut(|d| d.remove::<usize>(position));
            }
            return (None, None);
        }
        if keyboard && !button.clicked() {
            Popup::toggle_id(ctx, id);
            ctx.request_repaint();
        } else if !visible && !button.clicked() {
            return (None, None);
        }
        let start = items.iter().position(|o| o.2 == Some(true)).unwrap_or(0);
        let mut cursor = if visible {
            ctx.data(|d| d.get_temp::<usize>(position)).unwrap_or(start)
        } else {
            start
        };
        cursor = cursor.min(items.len() - 1);
        let (moved, activate) = navigate(ctx, visible, items.len(), &mut cursor);
        let width = Self::width(button, items);
        let mut result = None;
        let (alignment, space) = menu_anchor(menu_bounds(ctx), button.rect, width);
        // After closing a choice menu, focus returns to the trigger. On
        // reopening, Enter must reach the selected item, even when egui
        // also reports it as a click on that focused trigger.
        let mut menu = Popup::menu(button);
        if activate {
            menu = menu.open_memory(None);
        }
        let shown = layers::show_popup(
            menu.id(id)
                .align(alignment)
                .align_alternatives(&[])
                .width(width)
                .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
            |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 1.;
                egui::ScrollArea::vertical()
                    .id_salt(id.with("list"))
                    .max_height((space - 28.).clamp(96., 400.))
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        egui::Frame::NONE
                            .inner_margin(egui::Margin::same(tokens::FOCUS_RING_BLEED as i8))
                            .show(ui, |ui| {
                                result =
                                    self.rows(ui, items, &mut cursor, moved || !visible, activate);
                            });
                    });
            },
        );
        if visible && !Popup::is_id_open(ctx, id) && keyboard_focus_visible(ctx) {
            button.request_focus();
        }
        if Popup::is_id_open(ctx, id) {
            ctx.data_mut(|d| d.insert_temp(position, cursor));
        } else {
            ctx.data_mut(|d| d.remove::<usize>(position));
        }
        (result, shown.map(|menu| menu.response.rect))
    }
}

/// A typed ISO date remains editable. The calendar is a convenience for day
/// precision and never rewrites partial input when its popup is dismissed.
pub fn date_input(
    ui: &mut Ui,
    id: Id,
    value: &mut String,
    today: NaiveDate,
    weekdays: &str,
    today_label: &str,
    choose_date: &str,
) -> Response {
    let mut changed = false;
    let width = ui.available_width();
    let mut result = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = Space::XS;
            let edit = text_input(
                ui,
                value,
                TextInputSpec {
                    placeholder: "YYYY-MM-DD",
                    width: (width - tokens::BUTTON - Space::XS - 3.).max(54.),
                    ..TextInputSpec::new(id)
                },
            );
            let button = icon_button(ui, Icon::Calendar, choose_date, false);
            field_focus(ui, &button);
            let popup_id = Popup::default_response_id(&button);
            let ctx = ui.ctx();
            let is_open = Popup::is_id_open(ctx, popup_id);
            let key = id.with("calendar");
            let mut date = if is_open {
                ctx.data(|d| d.get_temp::<NaiveDate>(key)).unwrap_or(today)
            } else {
                NaiveDate::parse_from_str(&value.replace('/', "-"), "%Y-%m-%d").unwrap_or(today)
            };
            let mut pick = None;
            let bounds = menu_bounds(ctx);
            let side = day_size(ctx);
            let width = 7. * side + 6. * Space::XS + 2. * tokens::FOCUS_RING_BLEED;
            let height =
                7. * (side + Space::XS) + 2. * tokens::BUTTON + 2. * tokens::FOCUS_RING_BLEED + 24.;
            let (align, space) = menu_anchor(bounds, button.rect, width);
            let menu = if space >= height {
                Popup::menu(&button).align(align)
            } else {
                let x = button.rect.right().min(bounds.right());
                let y = (button.rect.bottom() - height * 0.5)
                    .min(bounds.bottom() - height)
                    .max(bounds.top());
                Popup::menu(&button)
                    .at_position(egui::pos2(x, y))
                    .align(RectAlign::BOTTOM_END)
            };
            let shown = layers::show_popup(
                menu.align_alternatives(&[])
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside),
                |ui| {
                    if is_open {
                        ui.input_mut(|i| {
                            for (k, days) in [
                                (Key::ArrowLeft, -1i64),
                                (Key::ArrowRight, 1),
                                (Key::ArrowUp, -7),
                                (Key::ArrowDown, 7),
                            ] {
                                if i.consume_key(Modifiers::NONE, k)
                                    && let Some(next) =
                                        date.checked_add_signed(chrono::Duration::days(days))
                                {
                                    date = next;
                                }
                            }
                            if i.consume_key(Modifiers::NONE, Key::Enter) {
                                pick = Some(date);
                            }
                        });
                    }
                    if let Some(next) = calendar(ui, date, today, weekdays, today_label, &mut pick)
                    {
                        date = next;
                    }
                    if pick.is_some() {
                        ui.close();
                    }
                },
            );
            if shown.is_some() {
                ctx.data_mut(|d| d.insert_temp(key, date));
            }
            if is_open && !Popup::is_id_open(ctx, popup_id) && keyboard_focus_visible(ctx) {
                button.request_focus();
            }
            if let Some(date) = pick {
                *value = date.format("%Y-%m-%d").to_string();
                changed = true;
            }
            edit
        })
        .inner;
    if changed {
        result.mark_changed();
    }
    result
}

fn day_size(ctx: &egui::Context) -> f32 {
    (tokens::look(ctx).text_size + 15.).max(28.)
}

fn calendar(
    ui: &mut Ui,
    date: NaiveDate,
    today: NaiveDate,
    weekdays: &str,
    today_label: &str,
    pick: &mut Option<NaiveDate>,
) -> Option<NaiveDate> {
    let side = day_size(ui.ctx());
    let width = 7. * side + 6. * Space::XS + 2. * tokens::FOCUS_RING_BLEED;
    ui.set_width(width);
    ui.spacing_mut().item_spacing = vec2(Space::XS, Space::XS);
    let mut next = None;
    egui::Frame::NONE
        .inner_margin(egui::Margin::same(tokens::FOCUS_RING_BLEED as i8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if icon_button(ui, Icon::ChevronLeft, "", false).clicked() {
                    next = date.checked_sub_months(Months::new(1));
                }
                animated_inline(ui, "calendar-month", (date.year(), date.month()), |ui| {
                    super::strong(ui, date.format("%Y-%m").to_string());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if icon_button(ui, Icon::ChevronRight, "", false).clicked() {
                        next = date.checked_add_months(Months::new(1));
                    }
                });
            });
            ui.horizontal(|ui| {
                for day in weekdays.split_whitespace().take(7) {
                    ui.allocate_ui_with_layout(
                        vec2(side, side),
                        egui::Layout::top_down(egui::Align::Center),
                        |ui| {
                            super::small(ui, day);
                        },
                    );
                }
            });
            let first = date.with_day(1).expect("first of month");
            let before = first.weekday().num_days_from_monday();
            let days = first
                .checked_add_months(Months::new(1))
                .map_or(31, |d| (d - first).num_days() as u32);
            animated_inline(ui, "days", (first, date), |ui| {
                for week in 0..(before + days).div_ceil(7) {
                    ui.horizontal(|ui| {
                        for col in 0..7 {
                            let cell = week * 7 + col;
                            let (r, res) = ui.allocate_exact_size(
                                vec2(side, side),
                                if (before..before + days).contains(&cell) {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                },
                            );
                            if cell < before || cell >= before + days {
                                continue;
                            }
                            let day = first + Days::new(u64::from(cell - before));
                            super::buttons::calendar_cell(
                                ui,
                                &res,
                                r,
                                day.day(),
                                day == date,
                                day == today,
                            );
                            if res.clicked() {
                                *pick = Some(day);
                            }
                        }
                    });
                }
            });
            if super::ghost(ui, today_label).clicked() {
                *pick = Some(today);
            }
        });
    next
}
