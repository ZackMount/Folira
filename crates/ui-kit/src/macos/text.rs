//! Native macOS CoreText + CoreGraphics text shaping, metrics, and rasterization.
//!
//! All font resolution, CJK/Latin fallback cascading, punctuation shaping, line breaking,
//! and Retina rasterization are delegated directly to macOS (`NSFont` + `CoreText` + `CoreGraphics`),
//! avoiding hardcoded system font paths, TTC face indices, or manual pixel/baseline tweaks.

mod ffi;
mod fonts;
pub(crate) mod glyphs;
pub(crate) mod highlight;
mod layout;
mod raster;

pub use fonts::{
    AlignX, FontMetrics, FontStyle, Measure, Pixels, Rasterized, WrapSpec, font_metrics,
    may_contain_color_emoji, resolve_font_file, resolve_system_font_file,
};
pub use highlight::highlight_spans;
pub use layout::{
    CharBox, CharLinesSpec, MeasuredLine, measure_char_lines, measure_line, measure_wrap,
};
pub use raster::{rasterize_line, rasterize_wrap};
