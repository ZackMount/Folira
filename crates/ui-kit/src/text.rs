//! GPU-atlas-backed native macOS CoreText text layout and rendering.
//!
//! All metrics, shaping, CJK/Latin fallback cascading, truncation, and wrapping come from
//! `crate::macos::text` (CoreText + CoreGraphics). Rasterized lines are packed into a shared
//! `egui::TextureHandle` atlas with 1 px transparent padding and drawn as single textured quads
//! tinted by vertex color.

use crate::{
    macos::text::{self as native, AlignX, FontStyle, Measure},
    tokens::{TextRole, look},
};
use egui::{
    Align, Color32, Context, Id, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Ui, pos2, vec2,
};
mod atlas;
pub(crate) use atlas::release_retired;
use atlas::{Key, WrapMode, with_atlas};
use std::sync::{Arc, Mutex};

const CAPTURE_ID: &str = "folira-coretext-capture";
const EPOCH_ID: &str = "folira-coretext-atlas-epoch";
const MIN_LIVE_EPOCH_ID: &str = "folira-coretext-atlas-min-live";

/// Monotonic epoch incremented only at start-of-frame atlas resets so retained paint caches
/// never replay stale glyph UVs.
#[must_use]
pub fn atlas_epoch(ctx: &Context) -> u64 {
    ctx.data(|d| d.get_temp::<u64>(Id::new(EPOCH_ID)))
        .unwrap_or(0)
}

/// Returns true if GPU textures from `saved_epoch` are still resident in memory.
#[must_use]
pub fn atlas_epoch_live(ctx: &Context, saved_epoch: u64) -> bool {
    let current = atlas_epoch(ctx);
    let min_live = ctx
        .data(|d| d.get_temp::<u64>(Id::new(MIN_LIVE_EPOCH_ID)))
        .unwrap_or(current);
    saved_epoch >= min_live && saved_epoch <= current
}

pub fn begin_capture(ctx: &Context) {
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(CAPTURE_ID),
            Arc::new(Mutex::new(Vec::<String>::new())),
        );
    });
}

/// Drain text strings recorded since [`begin_capture`].
///
/// # Panics
/// Panics only if the test capture mutex is poisoned.
#[must_use]
pub fn take_captured(ctx: &Context) -> Vec<String> {
    ctx.data_mut(|d| {
        d.get_temp::<Arc<Mutex<Vec<String>>>>(Id::new(CAPTURE_ID))
            .map_or_default(|buf| std::mem::take(&mut *buf.lock().expect("capture lock")))
    })
}

#[derive(Clone, Copy, Debug)]
pub struct Painted {
    pub quad: Rect,
    pub content_width: f32,
    pub baseline_y: f32,
    pub cap_height: f32,
    pub truncated: bool,
    pub lines: usize,
}

fn resolve_role(ctx: &Context, role: TextRole, strong: bool) -> (FontStyle, f32, bool) {
    let l = look(ctx);
    let font_id = role.font(l.text_size);
    let mono = matches!(role, TextRole::Mono | TextRole::MonoSmall);
    let style = match (
        mono,
        strong || matches!(role, TextRole::Heading | TextRole::Title),
    ) {
        (false, false) => FontStyle::Regular,
        (false, true) => FontStyle::Semibold,
        (true, false) => FontStyle::Mono,
        (true, true) => FontStyle::MonoBold,
    };
    (style, font_id.size, l.system_font)
}

fn emit_quad(paint: &Painter, texture_id: egui::TextureId, quad: Rect, uv: Rect, color: Color32) {
    let mut mesh = Mesh::with_texture(texture_id);
    mesh.add_rect_with_uv(quad, uv, color);
    paint.add(Shape::mesh(mesh));
}

fn snap(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

#[must_use]
pub fn measure_line(ctx: &Context, text: &str, role: TextRole, strong: bool) -> Measure {
    let (style, size, system) = resolve_role(ctx, role, strong);
    native::measure_line(text, style, size, system)
}

#[must_use]
pub fn measure_sized(ctx: &Context, text: &str, size: f32, mono: bool, strong: bool) -> Measure {
    let system = look(ctx).system_font;
    let style = match (mono, strong) {
        (false, false) => FontStyle::Regular,
        (false, true) => FontStyle::Semibold,
        (true, false) => FontStyle::Mono,
        (true, true) => FontStyle::MonoBold,
    };
    native::measure_line(text, style, size, system)
}

#[must_use]
pub fn measure_wrap(
    ctx: &Context,
    text: &str,
    role: TextRole,
    strong: bool,
    max_width: f32,
) -> Measure {
    let (style, size, system) = resolve_role(ctx, role, strong);
    native::measure_wrap(text, style, size, system, max_width)
}

#[must_use]
pub fn line_height(ctx: &Context, role: TextRole, strong: bool) -> f32 {
    let (style, size, system) = resolve_role(ctx, role, strong);
    native::font_metrics(style, size, system).line_height
}

#[must_use]
pub fn role_metrics(ctx: &Context, role: TextRole, strong: bool) -> native::FontMetrics {
    let (style, size, system) = resolve_role(ctx, role, strong);
    native::font_metrics(style, size, system)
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
        },
    );
}

#[derive(Clone, Copy)]
pub struct BaselineSpec {
    pub baseline_y: f32,
    pub role: TextRole,
    pub strong: bool,
    pub color: Color32,
    pub truncate: bool,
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
        WrapMode::Truncate(rect.width().max(1.0).floor().to_bits())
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
        },
    );
}

#[derive(Clone, Copy)]
pub struct SizedSpec {
    pub size: f32,
    pub mono: bool,
    pub strong: bool,
    pub truncate_width: Option<f32>,
}

pub fn paint_line_sized(
    paint: &Painter,
    rect: Rect,
    align: Align,
    text: &str,
    spec: SizedSpec,
    color: Color32,
) {
    let system = look(paint.ctx()).system_font;
    let style = match (spec.mono, spec.strong) {
        (false, false) => FontStyle::Regular,
        (false, true) => FontStyle::Semibold,
        (true, false) => FontStyle::Mono,
        (true, true) => FontStyle::MonoBold,
    };
    let mode = match spec.truncate_width {
        Some(w) => WrapMode::Truncate(w.max(1.0).ceil().to_bits()),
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
    let (style, size, system) = resolve_role(paint.ctx(), role, strong);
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
            mode: WrapMode::Truncate(limit.to_bits()),
            color,
            baseline_y: None,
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
        },
    );
}

fn paint_internal(paint: &Painter, req: DrawReq<'_>) {
    let size_tenths = (req.size.clamp(4.0, 200.0) * 10.0).round() as u16;
    let color_rgb = native::may_contain_color_emoji(req.text).then(|| {
        let [r, g, b, _] = req.color.to_srgba_unmultiplied();
        [r, g, b]
    });
    let key = Key {
        text: req.text.to_owned(),
        style: req.style,
        size_tenths,
        system: req.system,
        mode: req.mode,
        color_rgb,
    };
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
    if let Some(buf) = paint
        .ctx()
        .data(|d| d.get_temp::<Arc<Mutex<Vec<String>>>>(Id::new(CAPTURE_ID)))
    {
        buf.lock().expect("capture lock").push(req.text.to_owned());
    }
    let tint = if entry.color_bitmap {
        Color32::from_white_alpha(req.color.a())
    } else {
        req.color
    };
    emit_quad(paint, tex_id, quad, entry.uv, tint);
}

#[must_use]
pub fn highlight_spans(
    ctx: &Context,
    text: &str,
    role: TextRole,
    ranges: &[std::ops::Range<usize>],
) -> Vec<(f32, f32)> {
    let (style, size, system) = resolve_role(ctx, role, false);
    native::highlight_spans(text, style, size, system, ranges)
}

pub fn label_role(
    ui: &mut Ui,
    text: impl AsRef<str>,
    role: TextRole,
    strong: bool,
    color: Color32,
) -> Response {
    let text = text.as_ref();
    let m = measure_line(ui.ctx(), text, role, strong);
    let height = m.height_pt.max(18.0);
    let (rect, res) =
        ui.allocate_exact_size(vec2(m.width_pt.ceil().max(1.0), height), Sense::hover());
    paint_line(
        &ui.painter_at(rect),
        rect,
        Align::Min,
        text,
        role,
        strong,
        color,
    );
    res
}

pub fn wrap_label_role(
    ui: &mut Ui,
    text: impl AsRef<str>,
    role: TextRole,
    strong: bool,
    color: Color32,
) -> Response {
    let text = text.as_ref();
    let width = ui.available_width().max(1.0);
    let m = measure_wrap(ui.ctx(), text, role, strong, width);
    let (rect, res) = ui.allocate_exact_size(vec2(width, m.height_pt), Sense::hover());
    paint_wrapped(
        &ui.painter_at(rect.expand(1.0)),
        rect,
        Align::Min,
        text,
        role,
        strong,
        color,
    );
    res
}

pub fn truncate_label_role(
    ui: &mut Ui,
    text: impl AsRef<str>,
    role: TextRole,
    strong: bool,
    color: Color32,
) -> Response {
    let text = text.as_ref();
    let width = ui.available_width().max(1.0);
    let h = line_height(ui.ctx(), role, strong).max(18.0);
    let (rect, res) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
    paint_truncated(
        &ui.painter_at(rect),
        rect,
        Align::Min,
        text,
        role,
        strong,
        color,
    );
    res
}

#[must_use]
pub fn quad_bounds(pos: Pos2, width: f32, height: f32) -> Rect {
    Rect::from_min_size(pos, vec2(width, height))
}
