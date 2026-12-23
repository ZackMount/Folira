//! Shared sidebar, page header and scroll layout for native auxiliary windows.
use super::{Icon, PageAxis, animated_inline, animated_page_switch, glyph, strong};
use crate::{
    text,
    tokens::{self, Look, Space, TextRole, palette},
};
use egui::{Align, Context, Id, Layout, Rect, Sense, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

#[must_use]
pub fn page_window_height(look: Look, content_height: f32) -> Option<f32> {
    let chrome = 2. * look.margin
        + look.bar_height()
        + look.gap
        + look.header_height()
        + 4.
        + 2. * Space::MD
        + 2.;
    let needed = (chrome + content_height).ceil();
    (needed > 542.).then(|| needed.clamp(540., 680.))
}

#[must_use]
pub fn sidebar_width<'a>(
    ctx: &Context,
    labels: impl IntoIterator<Item = &'a str>,
    room: f32,
) -> f32 {
    let longest = labels
        .into_iter()
        .map(|label| {
            text::measure_line(ctx, label, TextRole::Body, true)
                .width_pt
                .ceil()
        })
        .fold(0_f32, f32::max);
    (longest + 64.).max(204.).min((room * 0.32).max(168.))
}

fn card(ui: &mut Ui, size: Vec2) -> Rect {
    let p = palette(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    tokens::shadow(ui.painter(), rect);
    ui.painter().rect(
        rect,
        tokens::look(ui.ctx()).rounding,
        p.base,
        (1., p.surface0),
        StrokeKind::Inside,
    );
    rect
}

pub enum SidebarAction<T> {
    Select(T),
    Content { last: bool },
    Close,
}

/// # Panics
/// A focused sidebar must have its current page in the navigation list.
pub fn sidebar_keys<T: Copy + PartialEq>(
    ctx: &Context,
    pages: &[T],
    current: T,
) -> Option<SidebarAction<T>> {
    use egui::{Key, Modifiers};
    let action = ctx.input_mut(|input| {
        let up = input.consume_key(Modifiers::NONE, Key::ArrowUp);
        let down = input.consume_key(Modifiers::NONE, Key::ArrowDown);
        if up || down {
            let idx = pages
                .iter()
                .position(|p| *p == current)
                .expect("current page");
            let next = if up { idx + pages.len() - 1 } else { idx + 1 };
            return Some(SidebarAction::Select(pages[next % pages.len()]));
        }
        if input.consume_key(Modifiers::NONE, Key::Escape) {
            return Some(SidebarAction::Close);
        }
        let last = super::take_tab(input, true);
        (last
            || super::take_tab(input, false)
            || input.consume_key(Modifiers::NONE, Key::ArrowRight)
            || super::take_activation(input, &[Key::Enter, Key::Space]))
        .then_some(SidebarAction::Content { last })
    });
    if action.is_some() {
        super::set_keyboard_focus_visible(ctx, true);
        ctx.request_repaint();
    }
    action
}

pub fn sidebar_ui(ui: &mut Ui, salt: impl std::hash::Hash, size: Vec2) -> Ui {
    let rect = card(ui, size);
    let mut nav = ui.new_child(
        UiBuilder::new()
            .id_salt(salt)
            .max_rect(rect.shrink(Space::SM))
            .layout(Layout::top_down(Align::Min)),
    );
    nav.set_clip_rect(rect.shrink(1.).intersect(ui.clip_rect()));
    nav
}

fn card_part<R>(
    ui: &mut Ui,
    id: Id,
    page: Option<usize>,
    stage: Rect,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    if let Some(page) = page {
        animated_page_switch(ui, id, page, PageAxis::Vertical, stage, body)
    } else {
        super::reveal::page_content(
            ui,
            id,
            stage,
            ui.clip_rect()
                .intersect(stage.expand(tokens::FOCUS_RING_BLEED)),
            false,
            body,
        )
    }
}

/// A standalone card passes None. Its parent already owns the slide and
/// snapshot, so nested headers and bodies need no additional tracks.
pub fn page_card<R>(
    ui: &mut Ui,
    id: Id,
    size: Vec2,
    page: Option<usize>,
    icon: Icon,
    title: &str,
    body: impl FnOnce(&mut Ui) -> R,
) -> R {
    let inner = card(ui, size).shrink(1.);
    let p = palette(ui.ctx());
    let (head, stage) =
        inner.split_top_bottom_at_y(inner.top() + tokens::look(ui.ctx()).header_height() + 4.);
    let text_rect = head.shrink2(vec2(tokens::PAD, 0.));
    let mut content_ui = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(inner)
            .layout(Layout::top_down(Align::Min)),
    );
    content_ui.set_clip_rect(inner.intersect(ui.clip_rect()));
    card_part(&mut content_ui, id.with("header"), page, text_rect, |ui| {
        ui.allocate_ui_with_layout(
            text_rect.size(),
            Layout::left_to_right(Align::Center),
            |ui| {
                glyph(ui, icon, p.accent[0]);
                animated_inline(ui, "card-heading", title, |ui| strong(ui, title));
            },
        );
    });
    content_ui
        .painter()
        .line_segment([head.left_bottom(), head.right_bottom()], (1., p.surface0));
    card_part(&mut content_ui, id.with("body"), page, stage, body)
}

pub fn page_scroll<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    scroll_body(ui, Space::MD, false, body)
}

/// Match the inset on both sides of a form and its fixed footer.
pub fn form_scroll<R>(ui: &mut Ui, reset: bool, body: impl FnOnce(&mut Ui) -> R) -> R {
    scroll_body(ui, Space::XL, reset, body)
}

fn scroll_body<R>(ui: &mut Ui, margin: f32, reset: bool, body: impl FnOnce(&mut Ui) -> R) -> R {
    let area = ui.available_rect_before_wrap();
    let bleed = tokens::FOCUS_RING_BLEED;
    let inset = Space::MD - bleed;
    // The floating scrollbar hugs the right edge. Leave room for it and the focus ring.
    let gutter = Space::XL - 2.;
    let rect = Rect::from_min_max(
        pos2(area.left() + margin - bleed, area.top() + inset),
        pos2(area.right() - 2., area.bottom() - inset),
    );
    let mut scroll = ui.new_child(
        UiBuilder::new()
            .id_salt("page-content")
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    scroll.set_clip_rect(area.intersect(ui.clip_rect()));
    let mut viewport = egui::ScrollArea::vertical()
        .id_salt("page-scroll")
        .auto_shrink([false, false]);
    if reset {
        viewport = viewport.vertical_scroll_offset(0.);
    }
    viewport
        .show(&mut scroll, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: bleed as i8,
                    right: gutter as i8,
                    top: bleed as i8,
                    bottom: bleed as i8,
                })
                .show(ui, |ui| {
                    ui.set_width((rect.width() - bleed - gutter).max(1.));
                    body(ui)
                })
                .inner
        })
        .inner
}
