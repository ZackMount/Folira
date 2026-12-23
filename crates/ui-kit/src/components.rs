use crate::{
    layers::{self, TooltipContent},
    motion::ScalarTrack,
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Align, Color32, Id, Rect, Response, Sense, StrokeKind, Ui, Vec2, pos2, vec2};

mod badges;
pub use badges::{BadgeItem, badge_strip, badge_strip_height};
mod breadcrumbs;
mod buttons;
mod callout;
mod fields;
mod token_field;
pub use fields::{
    begin_field_menus, choice, choice_focused, choice_popup, date_input, field_button, field_focus,
    field_issue, select_popup,
};
pub use token_field::token_input;
mod chrome;
// Bound first-frame CoreText work on unbounded user-defined lists.
const MAX_MEASURED_LABELS: usize = 128;
mod color_picker;
mod controls;
mod disclosure;
mod file_icons;
mod forms;
mod icon_button;
mod icons;
mod inputs;
mod keycaps;
mod layout;
mod markdown;
mod navigation;
mod sprites;
pub use navigation::{
    ARROWS, ControlKey, ControlKind, NavDir, control_key, pick_control_neighbor, take_activation,
    take_tab, toolbar_key,
};
mod notice;
mod pages;
pub use pages::{
    SidebarAction, form_scroll, page_card, page_scroll, page_window_height, sidebar_keys,
    sidebar_ui, sidebar_width,
};
mod reveal;
pub(crate) use reveal::{PageFrame, PageTransition, release_transitions};
mod segmented;
pub mod setup;
mod slots;
mod workspaces;
pub use workspaces::{workspace_pill, workspace_pill_height, workspace_strip};
mod suggestion;
pub use suggestion::suggestion_row;
mod table;

pub use breadcrumbs::{
    BreadcrumbFocus, path_breadcrumbs, path_breadcrumbs_focused, status_chip, status_indicator,
    status_path_button, status_trailing_mono,
};
pub use buttons::{
    ButtonSpec, MenuItemSpec, Size, Variant, button, confirm_buttons, ghost, menu_divider,
    menu_item, option_button, secondary, select_button,
};
pub use callout::status_callout;
pub use chrome::{
    action_button_fill, filter_chip, filter_chip_flow, rotated_icon_at, rotated_icon_on,
};
pub use color_picker::{
    ColorEdit, color_picker_inline, color_picker_inline_with_nav, color_swatch_button,
    palette_strip,
};
pub use controls::{
    CheckState, accent_pill, checkbox, checkbox_tristate, cycle_pill, cycle_pill_width, mono_pill,
    pill, pill_width, switch,
};
pub use disclosure::{DisclosureCaption, disclosure_row};
pub use file_icons::{paint_entry_hero_icon, paint_entry_icon, paint_vector_entry_icon};
pub use forms::*;
pub use icon_button::{
    copy_button, disclosure_button, disclosure_chevron, icon_button, icon_button_danger,
    icon_button_enabled, morph_icon_button,
};
pub use icons::{
    Icon, file_icon_texture, icon, icon_fitted_ink, icon_fitted_width, icon_on_baseline,
    icon_transformed, image_bytes_texture, invalidate_file_icon, prepare_navigation,
};
pub use inputs::{
    InputHighlight, InputSpanKind, TextAreaSpec, TextInputSpec, focus_ring, is_text_input_focused,
    is_text_input_id, keyboard_focus_visible, paint_focus_ring_if, set_keyboard_focus_visible,
    text_area, text_input, text_input_frame_rect,
};
pub use keycaps::{measure_shortcut_keys, shortcut_keys, shortcut_keys_at, shortcut_recorder};
pub use layout::*;
pub use markdown::{MarkdownBlock, MarkdownSpan, markdown_blocks, parse_markdown};
pub use notice::{NoticeCardSpec, NoticeOutcome, drag_app_card, notice_card};
pub use reveal::{
    PageAxis, animated_content_fade, animated_editor, animated_flow_height, animated_height,
    animated_height_measured, animated_inline, animated_list, animated_page_switch,
    animated_reveal, animated_rows, animated_section, clear_flow_height, clear_transition,
};
pub use segmented::{adjust_segment, segmented, segmented_or_menu};
pub use table::*;

fn ink(
    paint: &egui::Painter,
    rect: Rect,
    align: Align,
    text_str: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    text::paint_line(paint, rect, align, text_str, role, strong, color);
}

#[derive(Clone, Copy)]
pub enum SurfaceKind {
    Card,
    Inset,
    Elevated,
    Tinted(Tone),
    Canvas,
}

pub fn surface<T>(
    ui: &mut Ui,
    kind: SurfaceKind,
    padding: f32,
    body: impl FnOnce(&mut Ui) -> T,
) -> egui::InnerResponse<T> {
    let p = palette(ui.ctx());
    let mut frame = egui::Frame::new()
        .corner_radius(Radius::CARD)
        .inner_margin(padding);
    let (bg, edge) = match kind {
        SurfaceKind::Card => (p.base, p.surface0),
        SurfaceKind::Inset => (p.mantle, p.surface0),
        SurfaceKind::Elevated => {
            frame = frame.shadow(ui.visuals().window_shadow);
            (p.base, p.surface1)
        }
        SurfaceKind::Tinted(t) => {
            let style = p.tone(t);
            (style.bg, style.border)
        }
        SurfaceKind::Canvas => return frame.show(ui, body),
    };
    frame.fill(bg).stroke((1., edge)).show(ui, body)
}

/// Attach a delayed, 80%->100% spring-animated native CoreText tooltip to any widget response
/// (triggered on either pointer hover or visible keyboard focus after the configured dwell delay).
pub fn tooltip(res: Response, text_str: impl AsRef<str>) -> Response {
    let text_str = text_str.as_ref();
    if !text_str.is_empty() {
        layers::offer_tooltip(&res, 0, || TooltipContent::Plain(text_str.to_owned()));
    }
    res
}

/// Attach a delayed, spring-animated structured tooltip card (e.g. Treemap hover details or
/// Search syntax help) for both pointer hover and keyboard focus.
pub fn tooltip_card(
    res: Response,
    salt: u64,
    build: impl FnOnce() -> (String, Option<String>, Vec<(String, String)>),
) -> Response {
    layers::offer_tooltip(&res, salt, || {
        let (title, subtitle, rows) = build();
        TooltipContent::Card {
            title,
            subtitle,
            rows,
        }
    });
    res
}

pub fn glyph(ui: &mut Ui, g: Icon, color: Color32) {
    let (r, _response) = ui.allocate_exact_size(Vec2::splat(tokens::ICON), Sense::hover());
    icon(ui.painter(), r, g, color);
}

#[must_use]
pub fn badge_size(ctx: &egui::Context, label: &str) -> Vec2 {
    let m = text::measure_line(ctx, label, TextRole::MonoSmall, false);
    vec2(m.width_pt.ceil() + 14., (m.height_pt.ceil() + 6.).max(20.))
}

pub fn badge(ui: &mut Ui, text_str: impl AsRef<str>, tone: Tone) -> Response {
    let label = text_str.as_ref();
    let size = badge_size(ui.ctx(), label);
    let (r, res) = ui.allocate_exact_size(
        vec2(size.x.min(ui.available_width()), size.y),
        Sense::hover(),
    );
    badge_at(ui, r, label, tone);
    res
}

const BADGE_TRAILING: f32 = 18.;
const BADGE_CLOSE_HIT: f32 = 22.;

pub fn badge_button(
    ui: &mut Ui,
    text_str: impl AsRef<str>,
    trailing: Option<Icon>,
    tone: Tone,
) -> Response {
    let label = text_str.as_ref();
    let size = badge_size(ui.ctx(), label);
    let width = size.x
        + if trailing.is_some() {
            BADGE_TRAILING
        } else {
            0.
        };
    let (rect, res) = ui.allocate_exact_size(
        vec2(width.min(ui.available_width()), size.y),
        Sense::click(),
    );
    let res = res.on_hover_cursor(egui::CursorIcon::PointingHand);
    let pal = palette(ui.ctx());
    let style = pal.tone(tone);
    let hover = ScalarTrack::hover(ui.ctx(), res.id.with("badge-btn-hover"), res.hovered());
    let bg = if res.is_pointer_button_down_on() {
        mix(style.bg, style.fg, 0.14)
    } else {
        mix(style.bg, style.fg, 0.08 * hover)
    };
    let border = mix(style.border, style.fg, 0.22 * hover);
    let paint = ui.painter();
    paint.rect(
        rect,
        rect.height() / 2.,
        bg,
        (1., border),
        StrokeKind::Inside,
    );
    let text_rect = if trailing.is_some() {
        Rect::from_min_max(
            pos2(rect.left() + 7., rect.top()),
            pos2(
                (rect.right() - BADGE_CLOSE_HIT).max(rect.left() + 8.),
                rect.bottom(),
            ),
        )
    } else {
        rect
    };
    if width > rect.width() {
        let clipped = paint.with_clip_rect(text_rect);
        text::paint_truncated(
            &clipped,
            text_rect,
            Align::Min,
            label,
            TextRole::MonoSmall,
            false,
            style.fg,
        );
    } else {
        ink(
            paint,
            text_rect,
            if trailing.is_some() {
                Align::Min
            } else {
                Align::Center
            },
            label,
            TextRole::MonoSmall,
            false,
            style.fg,
        );
    }
    if let Some(ic) = trailing {
        let icon_rect =
            Rect::from_center_size(pos2(rect.right() - 12., rect.center().y), Vec2::splat(12.));
        icon(
            paint,
            icon_rect,
            ic,
            style.fg.gamma_multiply(0.75 + 0.25 * hover),
        );
    }
    res
}

pub fn badge_at(ui: &Ui, r: Rect, text_str: &str, tone: Tone) {
    let t = palette(ui.ctx()).tone(tone);
    let paint = ui.painter();
    paint.rect(r, r.height() / 2., t.bg, (1., t.border), StrokeKind::Inside);
    let inner = r.shrink2(vec2(5., 0.));
    let text_w = text::measure_line(ui.ctx(), text_str, TextRole::MonoSmall, false).width_pt;
    if text_w > inner.width() {
        let clipped = paint.with_clip_rect(inner.intersect(paint.clip_rect()));
        text::paint_truncated(
            &clipped,
            inner,
            Align::Min,
            text_str,
            TextRole::MonoSmall,
            false,
            t.fg,
        );
    } else {
        ink(
            paint,
            r,
            Align::Center,
            text_str,
            TextRole::MonoSmall,
            false,
            t.fg,
        );
    }
}

pub fn badge_compact_at(ui: &Ui, cell: Rect, text_str: &str, tone: Tone) {
    let m = text::measure_line(ui.ctx(), text_str, TextRole::MonoSmall, false);
    let w = (m.width_pt.ceil() + 14.).min((cell.width() - 8.).max(20.));
    let h = (m.height_pt.ceil() + 4.)
        .max(20.)
        .min((cell.height() - 4.).max(20.));
    let r = Rect::from_min_size(
        egui::pos2(cell.left() + 4., cell.center().y - h * 0.5),
        vec2(w, h),
    );
    badge_at(ui, r, text_str, tone);
}

pub fn status_dot(ui: &mut Ui, tone: Tone) {
    let (r, _res) = ui.allocate_exact_size(Vec2::splat(8.), Sense::hover());
    ui.painter()
        .circle_filled(r.center(), 3., palette(ui.ctx()).tone(tone).fg);
}

pub fn edge_fade(painter: &egui::Painter, rect: Rect, left: bool, right: bool, bg: Color32) {
    let w = 20.0_f32.min(rect.width() * 0.25);
    if w <= 1.0 {
        return;
    }
    let clear = Color32::TRANSPARENT;
    let add_quad = |r: Rect, c_left: Color32, c_right: Color32| {
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(r.left_top(), c_left);
        mesh.colored_vertex(r.right_top(), c_right);
        mesh.colored_vertex(r.right_bottom(), c_right);
        mesh.colored_vertex(r.left_bottom(), c_left);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(egui::Shape::mesh(mesh));
    };
    if left {
        add_quad(
            Rect::from_min_max(
                egui::pos2(rect.left() - 0.5, rect.top()),
                egui::pos2(rect.left(), rect.bottom()),
            ),
            bg,
            bg,
        );
        add_quad(
            Rect::from_min_max(rect.left_top(), egui::pos2(rect.left() + w, rect.bottom())),
            bg,
            clear,
        );
    }
    if right {
        add_quad(
            Rect::from_min_max(
                egui::pos2(rect.right() - w, rect.top()),
                rect.right_bottom(),
            ),
            clear,
            bg,
        );
        add_quad(
            Rect::from_min_max(
                rect.right_top(),
                egui::pos2(rect.right() + 0.5, rect.bottom()),
            ),
            bg,
            bg,
        );
    }
}

pub fn label(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Body, false, color)
}

pub fn strong(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Body, true, color)
}

pub fn heading(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Heading, true, color)
}

pub fn wrap_heading(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::wrap_label_role(ui, text_str, TextRole::Heading, true, color)
}

pub fn wrap_heading_styled(
    ui: &mut Ui,
    text_str: impl AsRef<str>,
    color: Color32,
    strikethrough: bool,
) -> Response {
    text::wrap_label_role_styled(ui, text_str, TextRole::Heading, true, color, strikethrough)
}

pub fn muted(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).overlay;
    text::label_role(ui, text_str, TextRole::Body, false, color)
}

pub fn small(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).subtext;
    text::label_role(ui, text_str, TextRole::Caption, false, color)
}

pub fn colored_label(ui: &mut Ui, color: Color32, text_str: impl AsRef<str>) -> Response {
    text::label_role(ui, text_str, TextRole::Body, false, color)
}

pub fn wrap_label(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::wrap_label_role(ui, text_str, TextRole::Body, false, color)
}

pub fn wrap_caption(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::wrap_label_role(ui, text_str, TextRole::Caption, false, color)
}

pub fn truncate_label(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::truncate_label_role(ui, text_str, TextRole::Body, false, color)
}

pub fn truncate_mono(ui: &mut Ui, text_str: impl AsRef<str>, color: Color32) -> Response {
    text::truncate_label_role(ui, text_str, TextRole::Mono, false, color)
}

pub fn mono(ui: &mut Ui, text_str: impl AsRef<str>) -> Response {
    let color = palette(ui.ctx()).text;
    text::label_role(ui, text_str, TextRole::Mono, false, color)
}

pub fn caption(ui: &mut Ui, text_str: impl AsRef<str>, numeric: bool) -> Response {
    let role = if numeric {
        TextRole::MonoSmall
    } else {
        TextRole::Caption
    };
    let color = palette(ui.ctx()).subtext;
    text::label_role(ui, text_str, role, false, color)
}

#[cfg(test)]
mod tests;

/// A four-module quiet zone and pixel-aligned cells keep the settled code
/// scannable. A single mesh lets the surrounding reveal transform it as a unit.
pub fn qr_matrix(ui: &mut Ui, width: usize, modules: &[bool]) {
    use egui::emath::GuiRounding;
    let scale = ui.ctx().pixels_per_point();
    let side = (width + 8) as f32;
    let cell = (ui.available_width().min(210.) * scale / side)
        .floor()
        .max(1.)
        / scale;
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(side * cell), Sense::hover());
    let start = rect.min.round_to_pixels(scale);
    ui.painter().rect_filled(
        Rect::from_min_size(start, rect.size()),
        Radius::CARD,
        tokens::QR_PAPER,
    );
    let mut mesh = egui::Mesh::default();
    for (i, &dark) in modules.iter().enumerate() {
        if dark {
            let xy = vec2((4 + i % width) as f32, (4 + i / width) as f32);
            mesh.add_colored_rect(
                Rect::from_min_size(start + xy * cell, Vec2::splat(cell)),
                tokens::QR_INK,
            );
        }
    }
    ui.painter().add(egui::Shape::mesh(mesh));
}
