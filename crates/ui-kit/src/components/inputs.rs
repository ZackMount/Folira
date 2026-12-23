use super::{Icon, glyph, icon_button};
use crate::{
    motion::ScalarTrack,
    text,
    tokens::{self, Radius, Space, TextRole, Tone, mix, palette},
};
use egui::{Id, Rect, Response, StrokeKind, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputSpanKind {
    Normal,
    Accent,
    Secondary,
    Warning,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputHighlight {
    pub range: std::ops::Range<usize>,
    pub kind: InputSpanKind,
}

#[derive(Clone, Copy)]
pub struct TextInputSpec<'a> {
    pub id: Id,
    pub placeholder: &'a str,
    pub compact_placeholder: Option<&'a str>,
    pub leading_icon: Option<Icon>,
    pub clearable: bool,
    pub password: bool,
    pub monospace: bool,
    pub width: f32,
    pub border_tone: Option<Tone>,
    pub highlights: &'a [InputHighlight],
}

impl TextInputSpec<'_> {
    pub fn new(id: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(id),
            placeholder: "",
            compact_placeholder: None,
            leading_icon: None,
            clearable: false,
            password: false,
            monospace: false,
            width: f32::INFINITY,
            border_tone: None,
            highlights: &[],
        }
    }
}

fn layout_highlighted_input(
    text_str: &str,
    wrap_width: f32,
    font_id: &egui::FontId,
    p: tokens::Palette,
    highlights: &[InputHighlight],
) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = wrap_width;
    let format_for = |kind: InputSpanKind| -> egui::text::TextFormat {
        let mut fmt = egui::text::TextFormat::simple(font_id.clone(), p.text);
        match kind {
            InputSpanKind::Normal => {}
            InputSpanKind::Accent => fmt.color = p.accent[0],
            InputSpanKind::Secondary => fmt.color = p.accent[1],
            InputSpanKind::Warning => {
                let tone = p.tone(Tone::Warning);
                fmt.color = tone.fg;
                fmt.underline = egui::Stroke::new(1.5_f32, tone.fg);
                fmt.background = tone.bg.gamma_multiply(0.55);
            }
            InputSpanKind::Error => {
                let tone = p.tone(Tone::Danger);
                fmt.color = tone.fg;
                fmt.underline = egui::Stroke::new(1.5_f32, tone.fg);
                fmt.background = tone.bg.gamma_multiply(0.65);
            }
        }
        fmt
    };
    let len = text_str.len();
    let mut cursor = 0usize;
    for h in highlights {
        let start = h.range.start.min(len);
        let end = h.range.end.min(len);
        if start < cursor
            || start >= end
            || !text_str.is_char_boundary(start)
            || !text_str.is_char_boundary(end)
        {
            continue;
        }
        if start > cursor {
            job.append(
                &text_str[cursor..start],
                0.,
                format_for(InputSpanKind::Normal),
            );
        }
        job.append(&text_str[start..end], 0., format_for(h.kind));
        cursor = end;
    }
    if cursor < len {
        job.append(&text_str[cursor..], 0., format_for(InputSpanKind::Normal));
    }
    job
}

fn clear_input(
    inner: &mut Ui,
    edit: &mut Response,
    text_value: &mut String,
    clear: bool,
    clear_t: f32,
) {
    if clear_t > 0.01 {
        let clicked = inner
            .scope(|ui| {
                ui.set_opacity(clear_t);
                if !clear {
                    ui.disable();
                }
                icon_button(ui, Icon::Close, "", false).clicked()
            })
            .inner;
        if clear && clicked {
            text_value.clear();
            edit.mark_changed();
            edit.request_focus();
        }
    }
}
fn edit_input(
    ui: &mut Ui,
    value: &mut String,
    build: impl for<'a> FnOnce(&'a mut String) -> egui::TextEdit<'a>,
    font_id: &egui::FontId,
    highlights: &[InputHighlight],
) -> Response {
    if highlights.is_empty() {
        return ui.add(build(value));
    }
    let p = palette(ui.ctx());
    let mut layouter = |ui: &Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
        let job = layout_highlighted_input(buf.as_str(), wrap_width, font_id, p, highlights);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    ui.add(build(value).layouter(&mut layouter))
}

fn finish_input(ui: &Ui, id: Id, rect: Rect, t: f32, tone_fg: Option<egui::Color32>) {
    let p = palette(ui.ctx());
    let (stroke_w, stroke_color) = if let Some(accent) = tone_fg {
        (
            1.25 + 0.35 * t,
            mix(mix(p.surface1, accent, 0.7), accent, t),
        )
    } else {
        (1. + 0.5 * t, mix(p.surface1, p.accent[0], t))
    };
    ui.painter().rect_stroke(
        rect,
        Radius::CONTROL,
        (stroke_w, stroke_color),
        StrokeKind::Inside,
    );
    record_text_input(ui.ctx(), id, rect);
}

pub fn text_input(ui: &mut Ui, text_value: &mut String, spec: TextInputSpec<'_>) -> Response {
    let p = palette(ui.ctx());
    let id = ui.make_persistent_id(spec.id);
    let t = ScalarTrack::hover(ui.ctx(), id.with("focus"), ui.memory(|m| m.has_focus(id)));
    let width = spec.width.min(ui.available_width()).max(40.);
    let role = if spec.monospace {
        TextRole::Mono
    } else {
        TextRole::Body
    };
    let font_id = role.id(ui.ctx());
    let row_h = (text::line_height(ui.ctx(), role, false).ceil() + 8.).max(tokens::BUTTON);
    let tone_fg = spec.border_tone.map(|tone| p.tone(tone).fg);
    let (outer_rect, _) = ui.allocate_exact_size(egui::vec2(width, row_h), egui::Sense::hover());
    ui.painter()
        .rect_filled(outer_rect, Radius::CONTROL, p.crust);

    let inner_rect = outer_rect.shrink2(egui::vec2(7., 0.));
    let mut inner = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("inner"))
            .max_rect(inner_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    inner.set_clip_rect(outer_rect.shrink(1.).intersect(ui.clip_rect()));
    inner.spacing_mut().item_spacing.x = Space::XS;
    inner.spacing_mut().interact_size.y = row_h;

    if let Some(g) = spec.leading_icon {
        let idle = tone_fg.map_or(p.overlay, |c| mix(p.overlay, c, 0.7));
        let active = tone_fg.unwrap_or(p.accent[0]);
        glyph(&mut inner, g, mix(idle, active, t * 0.7));
    }
    let placeholder = if let Some(short) = spec.compact_placeholder
        && text_value.is_empty()
        && text::measure_line(ui.ctx(), spec.placeholder, role, false)
            .width_pt
            .ceil()
            > inner.available_width()
    {
        short
    } else {
        spec.placeholder
    };
    if !spec.password {
        crate::fonts::request_input_glyphs(
            ui.ctx(),
            if text_value.is_empty() {
                placeholder
            } else {
                text_value
            },
        );
    }
    let clear = spec.clearable && !text_value.is_empty();
    let clear_t = ScalarTrack::hover(ui.ctx(), id.with("clear-vis"), clear);
    let clear_reserve = if clear || clear_t > 0.01 {
        (tokens::BUTTON + Space::XS) * clear_t
    } else {
        0.
    };
    let edit_w = (inner.available_width() - clear_reserve).max(8.);
    let edit_rect = Rect::from_min_size(
        egui::pos2(inner.cursor().left(), inner_rect.top()),
        egui::vec2(edit_w, row_h),
    );
    let mut edit_ui = inner.new_child(
        egui::UiBuilder::new()
            .id_salt(id.with("edit-slot"))
            .max_rect(edit_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    edit_ui.set_clip_rect(edit_rect.intersect(inner.clip_rect()));
    edit_ui.spacing_mut().interact_size.y = row_h;

    let highlights = if spec.password {
        &[][..]
    } else {
        spec.highlights
    };
    let mut edit = edit_input(
        &mut edit_ui,
        text_value,
        |value| {
            egui::TextEdit::singleline(value)
                .id(id)
                .frame(false)
                .margin(egui::Margin::symmetric(0, 4))
                .clip_text(true)
                .font(font_id.clone())
                .password(spec.password)
                .hint_text(placeholder)
                .desired_width(edit_w)
        },
        &font_id,
        highlights,
    );
    inner.advance_cursor_after_rect(edit_rect);

    clear_input(&mut inner, &mut edit, text_value, clear, clear_t);
    finish_input(ui, id, outer_rect, t, tone_fg);
    edit
}

#[derive(Clone, Copy)]
pub struct TextAreaSpec<'a> {
    pub highlights: &'a [InputHighlight],
    pub border_tone: Option<Tone>,
    pub id: Id,
    pub monospace: bool,
    pub placeholder: &'a str,
    pub min_rows: usize,
    pub max_height: f32,
}

impl TextAreaSpec<'_> {
    pub fn new(id_salt: impl std::hash::Hash) -> Self {
        Self {
            id: Id::new(id_salt),
            monospace: true,
            highlights: &[],
            border_tone: None,
            placeholder: "",
            min_rows: 10,
            max_height: 300.,
        }
    }
}

pub fn text_area(ui: &mut Ui, text_value: &mut String, spec: TextAreaSpec<'_>) -> Response {
    crate::fonts::request_input_glyphs(ui.ctx(), text_value);
    let p = palette(ui.ctx());
    let id = ui.make_persistent_id(spec.id);
    let t = ScalarTrack::hover(ui.ctx(), id.with("focus"), ui.memory(|m| m.has_focus(id)));
    let width = ui.available_width().max(80.);
    let role = if spec.monospace {
        TextRole::Mono
    } else {
        TextRole::Body
    };
    let frame = egui::Frame::new()
        .fill(p.crust)
        .corner_radius(Radius::CONTROL)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width((width - 20.).max(40.));
            egui::ScrollArea::vertical()
                .id_salt(id.with("scroll"))
                .min_scrolled_height(spec.max_height.min(64.))
                .max_height(spec.max_height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let font = role.id(ui.ctx());
                    edit_input(
                        ui,
                        text_value,
                        |value| {
                            egui::TextEdit::multiline(value)
                                .id(id)
                                .frame(false)
                                .font(font.clone())
                                .hint_text(spec.placeholder)
                                .min_size(egui::vec2(0., spec.max_height))
                                .desired_rows(spec.min_rows)
                                .desired_width(f32::INFINITY)
                                .lock_focus(false)
                        },
                        &font,
                        spec.highlights,
                    )
                })
                .inner
        });
    finish_input(
        ui,
        id,
        frame.response.rect,
        t,
        spec.border_tone.map(|tone| p.tone(tone).fg),
    );
    frame.inner
}

const KB_FOCUS_VISIBLE_KEY: &str = "ui-kit-kb-focus-visible";

#[derive(Default, Clone)]
struct TextInputRegistry {
    last_pass: u64,
    prev: Vec<(Id, Rect)>,
    cur: Vec<(Id, Rect)>,
}

fn text_input_registry_key(ctx: &egui::Context) -> Id {
    Id::new(("ui-kit-text-input-registry", ctx.viewport_id()))
}

pub(super) fn record_text_input(ctx: &egui::Context, id: Id, frame_rect: Rect) {
    let pass = ctx.cumulative_pass_nr();
    let key = text_input_registry_key(ctx);
    ctx.data_mut(|d| {
        let mut reg = d.get_temp::<TextInputRegistry>(key).unwrap_or_default();
        if reg.last_pass != pass {
            reg.prev = std::mem::take(&mut reg.cur);
            reg.last_pass = pass;
        }
        if let Some(slot) = reg.cur.iter_mut().find(|(existing, _)| *existing == id) {
            slot.1 = frame_rect;
        } else {
            reg.cur.push((id, frame_rect));
        }
        d.insert_temp(key, reg);
    });
}

/// Returns `true` when `id` belongs to a rendered [`text_input`] (or [`crate::components::numeric_input`]) in this viewport.
#[must_use]
pub fn is_text_input_id(ctx: &egui::Context, id: Id) -> bool {
    let key = text_input_registry_key(ctx);
    ctx.data(|d| {
        d.get_temp::<TextInputRegistry>(key).is_some_and(|reg| {
            reg.cur.iter().any(|(x, _)| *x == id) || reg.prev.iter().any(|(x, _)| *x == id)
        })
    })
}

/// Returns `true` only when egui keyboard focus currently sits inside a real [`text_input`] widget,
/// never on buttons, switches, or pills.
#[must_use]
pub fn is_text_input_focused(ctx: &egui::Context) -> bool {
    ctx.memory(egui::Memory::focused)
        .is_some_and(|id| is_text_input_id(ctx, id))
}

/// Returns the outer visual frame rect recorded for a [`text_input`] widget.
#[must_use]
pub fn text_input_frame_rect(ctx: &egui::Context, id: Id) -> Option<Rect> {
    let key = text_input_registry_key(ctx);
    ctx.data(|d| {
        d.get_temp::<TextInputRegistry>(key).and_then(|reg| {
            reg.cur
                .iter()
                .chain(reg.prev.iter())
                .find(|(x, _)| *x == id)
                .map(|(_, r)| *r)
        })
    })
}

/// Mark whether keyboard focus rings (`:focus-visible` style) should be rendered.
pub fn set_keyboard_focus_visible(ctx: &egui::Context, visible: bool) {
    ctx.data_mut(|d| d.insert_temp(Id::new(KB_FOCUS_VISIBLE_KEY), visible));
    crate::layers::set_keyboard_focus_active(ctx, visible);
}

#[must_use]
pub fn keyboard_focus_visible(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(KB_FOCUS_VISIBLE_KEY)))
        .unwrap_or(false)
}

/// Paint a crisp double-contrast keyboard focus ring around `rect` so focused buttons, pills,
/// chips, and switches remain unmistakable even on high-contrast monochrome surfaces.
pub fn focus_ring(painter: &egui::Painter, rect: Rect, radius: f32, p: tokens::Palette) {
    let halo = rect.expand(1.0);
    let ring = rect.expand(2.5);
    painter.rect_stroke(
        halo,
        radius + 1.0,
        (1.5, p.base.gamma_multiply(0.92)),
        StrokeKind::Outside,
    );
    painter.rect_stroke(ring, radius + 2.5, (2.0, p.accent[0]), StrokeKind::Inside);
}

/// Paint [`focus_ring`] when `focused` is true and keyboard navigation is active.
pub fn paint_focus_ring_if(ui: &Ui, rect: Rect, radius: f32, focused: bool) {
    if focused && keyboard_focus_visible(ui.ctx()) {
        // `Painter::with_clip_rect` only intersects (never expands) clip rects, so callers and
        // scroll/transition containers must reserve `tokens::FOCUS_RING_BLEED` around controls.
        focus_ring(ui.painter(), rect, radius, palette(ui.ctx()));
        crate::layers::note_keyboard_focus_rect(ui.ctx(), rect);
    }
}
