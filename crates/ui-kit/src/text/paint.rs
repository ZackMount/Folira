use super::atlas::{Entry, Key, WrapMode, with_atlas};
use super::{CAPTURE_ID, is_layout_animating, resolve_role};
use crate::{
    macos::text::{self as native, AlignX, FontStyle},
    tokens::{TextRole, look},
};
use egui::{Align, Color32, Id, Mesh, Painter, Rect, Shape, pos2, vec2};
use std::{
    cell::RefCell,
    sync::{Arc, Mutex},
};

/// Layout kind recorded alongside a painted CoreText quad so diff transitions can slice exact
/// character/line sub-quads without re-rasterizing text.
#[derive(Clone, Copy, Debug)]
pub(crate) enum TextLayoutKind {
    Line { baseline_from_top_pt: f32 },
    Wrap { max_width: f32, align: AlignX },
}

/// Metadata for a single untruncated CoreText quad painted during an active text-record scope.
#[derive(Clone, Debug)]
pub(crate) struct TextQuadMeta {
    pub tex_id: egui::TextureId,
    pub quad: Rect,
    pub uv: Rect,
    pub tint: Color32,
    pub ink_color: Color32,
    pub text: String,
    pub style: FontStyle,
    pub size: f32,
    pub system: bool,
    pub pad_pt: f32,
    pub layout: TextLayoutKind,
}

thread_local! {
    static TEXT_RECORD_STACK: RefCell<Vec<Vec<TextQuadMeta>>> = const { RefCell::new(Vec::new()) };
}

/// RAII scope capturing every untruncated CoreText quad emitted within a closure.
pub(crate) struct TextRecordGuard {
    active: bool,
}

impl TextRecordGuard {
    pub(crate) fn finish(mut self) -> Vec<TextQuadMeta> {
        self.active = false;
        TEXT_RECORD_STACK.with(|s| s.borrow_mut().pop().unwrap_or_default())
    }
}

impl Drop for TextRecordGuard {
    fn drop(&mut self) {
        if self.active {
            TEXT_RECORD_STACK.with(|s| {
                let _ = s.borrow_mut().pop();
            });
        }
    }
}

pub(crate) fn begin_text_record() -> TextRecordGuard {
    TEXT_RECORD_STACK.with(|s| s.borrow_mut().push(Vec::new()));
    TextRecordGuard { active: true }
}

fn record_text_quad(
    req: &DrawReq<'_>,
    mode: WrapMode,
    entry: &Entry,
    tex_id: egui::TextureId,
    quad: Rect,
    tint: Color32,
) {
    if entry.truncated || req.strikethrough || req.text.is_empty() {
        return;
    }
    TEXT_RECORD_STACK.with(|s| {
        let mut stack = s.borrow_mut();
        if stack.is_empty() {
            return;
        }
        let layout = match mode {
            WrapMode::Line | WrapMode::Truncate(_) => TextLayoutKind::Line {
                baseline_from_top_pt: entry.baseline_from_top_pt,
            },
            WrapMode::Wrap(w, align) => TextLayoutKind::Wrap {
                max_width: if w == u32::MAX {
                    16384.0
                } else {
                    f32::from_bits(w)
                },
                align,
            },
        };
        let meta = TextQuadMeta {
            tex_id,
            quad,
            uv: entry.uv,
            tint,
            ink_color: req.color,
            text: req.text.to_owned(),
            style: req.style,
            size: req.size,
            system: req.system,
            pad_pt: entry.pad_pt,
            layout,
        };
        if let Some((last, rest)) = stack.split_last_mut() {
            for frame in rest {
                frame.push(meta.clone());
            }
            last.push(meta);
        }
    });
}

fn emit_quad(paint: &Painter, texture_id: egui::TextureId, quad: Rect, uv: Rect, color: Color32) {
    let mut mesh = Mesh::with_texture(texture_id);
    mesh.add_rect_with_uv(quad, uv, color);
    paint.add(Shape::mesh(mesh));
}

fn snap(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

#[derive(Clone, Copy)]
struct DrawReq<'a> {
    rect: Rect,
    align: Align,
    text: &'a str,
    style: FontStyle,
    size: f32,
    system: bool,
    mode: WrapMode,
    color: Color32,
    baseline_y: Option<f32>,
    strikethrough: bool,
}

#[derive(Clone, Copy)]
pub struct BaselineSpec {
    pub baseline_y: f32,
    pub role: TextRole,
    pub strong: bool,
    pub color: Color32,
    pub truncate: bool,
}

#[derive(Clone, Copy)]
pub struct SizedSpec {
    pub size: f32,
    pub mono: bool,
    pub strong: bool,
    pub truncate_width: Option<f32>,
}

pub fn paint_line(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Line,
            color,
            baseline_y: None,
            strikethrough: false,
        },
    );
}

pub fn paint_line_strikethrough(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Line,
            color,
            baseline_y: None,
            strikethrough: true,
        },
    );
}

pub fn paint_on_baseline(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    spec: BaselineSpec,
) {
    let (style, size, system) = resolve_role(paint.ctx(), spec.role, spec.strong);
    let mode = if spec.truncate {
        if rect.width() <= 0.0 {
            return;
        }
        WrapMode::Truncate(rect.width().floor().to_bits())
    } else {
        WrapMode::Line
    };
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode,
            color: spec.color,
            baseline_y: Some(spec.baseline_y),
            strikethrough: false,
        },
    );
}

pub fn paint_line_sized(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    spec: SizedSpec,
    color: Color32,
) {
    paint_line_sized_inner(paint, rect, align, text, spec, color, false);
}

pub fn paint_line_sized_strikethrough(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    spec: SizedSpec,
    color: Color32,
) {
    paint_line_sized_inner(paint, rect, align, text, spec, color, true);
}

fn paint_line_sized_inner(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    spec: SizedSpec,
    color: Color32,
    strikethrough: bool,
) {
    let system = look(paint.ctx()).system_font;
    let style = match (spec.mono, spec.strong) {
        (false, false) => FontStyle::Regular,
        (false, true) => FontStyle::Semibold,
        (true, false) => FontStyle::Mono,
        (true, true) => FontStyle::MonoBold,
    };
    let mode = match spec.truncate_width {
        Some(w) if w <= 0.0 => return,
        Some(w) => WrapMode::Truncate(w.ceil().to_bits()),
        None => WrapMode::Line,
    };
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size: spec.size,
            system,
            mode,
            color,
            baseline_y: None,
            strikethrough,
        },
    );
}

pub fn paint_truncated(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    if rect.width() <= 0.0 {
        return;
    }
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    let limit = rect.width().floor();
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Truncate(limit.to_bits()),
            color,
            baseline_y: None,
            strikethrough: false,
        },
    );
}

pub fn paint_truncated_strikethrough(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    if rect.width() <= 0.0 {
        return;
    }
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    let limit = rect.width().floor();
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Truncate(limit.to_bits()),
            color,
            baseline_y: None,
            strikethrough: true,
        },
    );
}

pub fn paint_wrapped(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    let align_x = match align {
        Align::Min => AlignX::Left,
        Align::Center => AlignX::Center,
        Align::Max => AlignX::Right,
    };
    let limit = rect.width().max(1.0).floor();
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Wrap(limit.to_bits(), align_x),
            color,
            baseline_y: None,
            strikethrough: false,
        },
    );
}

pub fn paint_wrapped_strikethrough(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    role: TextRole,
    strong: bool,
    color: Color32,
) {
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
    let align_x = match align {
        Align::Min => AlignX::Left,
        Align::Center => AlignX::Center,
        Align::Max => AlignX::Right,
    };
    let limit = rect.width().max(1.0).floor();
    paint_internal(
        paint,
        DrawReq {
            rect,
            align,
            text,
            style,
            size,
            system,
            mode: WrapMode::Wrap(limit.to_bits(), align_x),
            color,
            baseline_y: None,
            strikethrough: true,
        },
    );
}

/// Canonicalize widths that do not actually clip or wrap the text so animating container widths
/// reuse one cached glyph run instead of thrashing the atlas.
fn canonical_wrap_mode(ctx: &egui::Context, req: &DrawReq<'_>) -> WrapMode {
    match req.mode {
        WrapMode::Truncate(w) => {
            let limit = f32::from_bits(w);
            let natural = native::measure_line(req.text, req.style, req.size, req.system).width_pt;
            if natural <= limit {
                WrapMode::Line
            } else if is_layout_animating(ctx) {
                // During active tile width springs, quantize truncation to 32 pt steps (while the
                // quad remains strictly clipped to `req.rect`) so 120 Hz layout motion never
                // rasterizes 30 distinct CoreText bitmaps per visible row.
                let bucket = ((limit / 32.0).floor() * 32.0).max(8.0);
                WrapMode::Truncate(bucket.to_bits())
            } else {
                WrapMode::Truncate(w)
            }
        }
        WrapMode::Wrap(w, AlignX::Left) if !req.text.contains('\n') => {
            let limit = f32::from_bits(w);
            let natural = native::measure_line(req.text, req.style, req.size, req.system).width_pt;
            if natural <= limit {
                WrapMode::Wrap(u32::MAX, AlignX::Left)
            } else {
                WrapMode::Wrap(w, AlignX::Left)
            }
        }
        other => other,
    }
}

pub(crate) fn record_label(paint: &Painter, text: &str) {
    if let Some(buf) = paint
        .ctx()
        .data(|d| d.get_temp::<Arc<Mutex<Vec<String>>>>(Id::new(CAPTURE_ID)))
    {
        buf.lock().expect("capture lock").push(text.to_owned());
    }
}

fn atlas_key(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    mode: WrapMode,
    color_rgb: Option<[u8; 3]>,
) -> Key {
    Key {
        text: text.to_owned(),
        style,
        size_tenths: (size.clamp(4.0, 200.0) * 10.0).round() as u16,
        system,
        mode,
        color_rgb,
    }
}

pub(crate) fn prepare_navigation_label(ctx: &egui::Context, label: &str, strong: bool) {
    let (style, size, system) = resolve_role(ctx, TextRole::Body, strong);
    let key = atlas_key(label, style, size, system, WrapMode::Line, None);
    with_atlas(ctx, |atlas, scale| {
        atlas.get_or_insert(ctx, key, size, scale);
    });
}

fn paint_internal(paint: &Painter, req: DrawReq<'_>) {
    let color_rgb = native::may_contain_color_emoji(req.text).then(|| {
        let [r, g, b, _] = req.color.to_srgba_unmultiplied();
        [r, g, b]
    });
    let mode = canonical_wrap_mode(paint.ctx(), &req);
    let key = atlas_key(req.text, req.style, req.size, req.system, mode, color_rgb);
    let (found, scale) = with_atlas(paint.ctx(), |atlas, scale| {
        (
            atlas.get_or_insert(paint.ctx(), key, req.size, scale),
            scale,
        )
    });
    let Some((entry, tex_id)) = found else {
        return;
    };
    if entry.width_pt <= 0.0 || entry.height_pt <= 0.0 {
        return;
    }

    let (x, y) = match req.mode {
        WrapMode::Wrap(_, _) => (
            req.rect.left() - entry.pad_pt,
            req.rect.top() - entry.pad_pt,
        ),
        WrapMode::Line | WrapMode::Truncate(_) => {
            let x = match req.align {
                Align::Min => req.rect.left() - entry.pad_pt,
                Align::Center => req.rect.center().x - entry.content_width_pt * 0.5 - entry.pad_pt,
                Align::Max => req.rect.right() - entry.content_width_pt - entry.pad_pt,
            };
            let y = match req.baseline_y {
                Some(baseline_y) => baseline_y - entry.baseline_from_top_pt,
                // Align the line's script-aware optical vertical midpoint directly to `req.rect.center().y`.
                None => req.rect.center().y - entry.optical_mid_from_top_pt,
            };
            (x, y)
        }
    };
    let quad = Rect::from_min_size(
        pos2(snap(x, scale), snap(y, scale)),
        vec2(entry.width_pt, entry.height_pt),
    );
    record_label(paint, req.text);
    let tint = if entry.color_bitmap {
        Color32::from_white_alpha(req.color.a())
    } else {
        req.color
    };
    let clipped_paint;
    let target = if matches!(req.mode, WrapMode::Truncate(_))
        && (quad.left() < req.rect.left() - entry.pad_pt - 2.0
            || quad.right() > req.rect.right() + entry.pad_pt + 2.0)
    {
        let clip = paint.clip_rect();
        let horiz = Rect::from_min_max(
            pos2(req.rect.left() - entry.pad_pt, clip.top()),
            pos2(req.rect.right() + entry.pad_pt, clip.bottom()),
        );
        clipped_paint = paint.with_clip_rect(clip.intersect(horiz));
        &clipped_paint
    } else {
        paint
    };
    emit_quad(target, tex_id, quad, entry.uv, tint);
    record_text_quad(&req, mode, &entry, tex_id, quad, tint);
    if req.strikethrough && entry.content_width_pt > 0.0 {
        paint_strikes(target, quad, &entry, &req, scale);
    }
}

/// Strike each wrapped line across its own ink only, not the widest line's.
fn paint_strikes(paint: &Painter, quad: Rect, entry: &Entry, req: &DrawReq<'_>, scale: f32) {
    let x0 = snap(quad.left() + entry.pad_pt, scale);
    let stroke_w = (req.size * 0.085).clamp(1.0, 1.5);
    let lines = entry.lines.max(1);
    let step_y = if lines > 1 {
        (entry.height_pt - 2.0 * entry.pad_pt).max(req.size) / f32::from(lines)
    } else {
        0.0
    };
    for row in 0..lines {
        let y_mid = snap(
            quad.top() + entry.optical_mid_from_top_pt + f32::from(row) * step_y,
            scale,
        );
        let width = entry
            .line_widths
            .get(usize::from(row))
            .copied()
            .unwrap_or(entry.content_width_pt);
        let x1 = snap(quad.left() + entry.pad_pt + width, scale);
        paint.line_segment([pos2(x0, y_mid), pos2(x1, y_mid)], (stroke_w, req.color));
    }
}
