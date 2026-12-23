//! GPU-atlas-backed native macOS CoreText text layout and rendering.
//!
//! All metrics, shaping, CJK/Latin fallback cascading, truncation, and wrapping come from
//! `crate::macos::text` (CoreText + CoreGraphics). Rasterized lines are packed into a shared
//! `egui::TextureHandle` atlas with 1 px transparent padding and drawn as single textured quads
//! tinted by vertex color.

use crate::{
    macos::text::{self as native, FontStyle, Measure},
    tokens::{TextRole, look},
};
use egui::{Align, Color32, Context, Id, Pos2, Rect, Response, Sense, Ui, vec2};
use std::sync::{Arc, Mutex};

mod atlas;
pub use atlas::frame_text_bounds;
mod paint;

pub(crate) use atlas::release_retired;
pub use paint::{
    BaselineSpec, SizedSpec, paint_line, paint_line_sized, paint_line_sized_strikethrough,
    paint_line_strikethrough, paint_on_baseline, paint_truncated, paint_truncated_strikethrough,
    paint_wrapped, paint_wrapped_strikethrough,
};
pub(crate) use paint::{
    TextLayoutKind, TextQuadMeta, begin_text_record, prepare_navigation_label, record_label,
};

pub(super) const CAPTURE_ID: &str = "folira-coretext-capture";
const EPOCH_ID: &str = "folira-coretext-atlas-epoch";
const MIN_LIVE_EPOCH_ID: &str = "folira-coretext-atlas-min-live";
const LAYOUT_ANIMATING_ID: &str = "folira-coretext-layout-animating";

/// Mark whether the current tile/container width is actively springing so truncation widths can
/// bucket cleanly during motion instead of thrashing CoreText on every 120 Hz frame.
pub(crate) fn set_layout_animating(ctx: &Context, active: bool) -> bool {
    let key = Id::new(LAYOUT_ANIMATING_ID);
    let prev = ctx.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    if prev != active {
        ctx.data_mut(|d| d.insert_temp(key, active));
    }
    prev
}

pub(super) fn is_layout_animating(ctx: &Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::new(LAYOUT_ANIMATING_ID)))
        .unwrap_or(false)
}

pub(super) fn epoch_id(scale_bits: u32) -> Id {
    Id::new((EPOCH_ID, scale_bits))
}

pub(super) fn min_live_epoch_id(scale_bits: u32) -> Id {
    Id::new((MIN_LIVE_EPOCH_ID, scale_bits))
}

/// Monotonic epoch incremented only at start-of-frame atlas resets so retained paint caches
/// never replay stale glyph UVs.
#[must_use]
pub fn atlas_epoch(ctx: &Context) -> u64 {
    let scale_bits = ctx.pixels_per_point().max(1.0).to_bits();
    ctx.data(|d| d.get_temp::<u64>(epoch_id(scale_bits)))
        .unwrap_or(0)
}

/// Returns true if GPU textures from `saved_epoch` are still resident in memory.
#[must_use]
pub fn atlas_epoch_live(ctx: &Context, saved_epoch: u64) -> bool {
    let scale_bits = ctx.pixels_per_point().max(1.0).to_bits();
    let current = atlas_epoch(ctx);
    let min_live = ctx
        .data(|d| d.get_temp::<u64>(min_live_epoch_id(scale_bits)))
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

pub(super) fn resolve_role(ctx: &Context, role: TextRole, strong: bool) -> (FontStyle, f32, bool) {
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
    paint_line(ui.painter(), rect, Align::Min, text, role, strong, color);
    res
}

pub fn wrap_label_role(
    ui: &mut Ui,
    text: impl AsRef<str>,
    role: TextRole,
    strong: bool,
    color: Color32,
) -> Response {
    wrap_label_role_styled(ui, text, role, strong, color, false)
}

pub fn wrap_label_role_styled(
    ui: &mut Ui,
    text: impl AsRef<str>,
    role: TextRole,
    strong: bool,
    color: Color32,
    strikethrough: bool,
) -> Response {
    let text = text.as_ref();
    let width = ui.available_width().max(1.0);
    let m = measure_wrap(ui.ctx(), text, role, strong, width);
    let (rect, res) = ui.allocate_exact_size(vec2(width, m.height_pt), Sense::hover());
    if strikethrough {
        paint_wrapped_strikethrough(ui.painter(), rect, Align::Min, text, role, strong, color);
    } else {
        paint_wrapped(ui.painter(), rect, Align::Min, text, role, strong, color);
    }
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
    paint_truncated(ui.painter(), rect, Align::Min, text, role, strong, color);
    res
}

#[must_use]
pub fn quad_bounds(pos: Pos2, width: f32, height: f32) -> Rect {
    Rect::from_min_size(pos, vec2(width, height))
}
