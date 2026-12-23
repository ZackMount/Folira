use super::ffi::{
    CFDictionaryRef, CFRetain, CFURLCopyFileSystemPath, CGColorSpaceCreateDeviceGray,
    CGColorSpaceCreateDeviceRGB, CGColorSpaceRef, CGColorSpaceRelease, CTFontCopyAttribute,
    CTFontCopyPostScriptName, CTFontCreateWithName, CTFontGetAscent, CTFontGetCapHeight,
    CTFontGetDescent, CTFontGetLeading, CTFontGetXHeight, CTFontRef, CTParagraphStyleRef, CfRef,
    POSIX_PATH_STYLE, cf_string, create_line, from_cf_string, kCTFontURLAttribute, make_attrs,
    make_paragraph,
};
use super::raster::measure_ink_mid_above_baseline;
use objc2::{ClassType, msg_send, rc::Retained};
use objc2_app_kit::{NSFont, NSFontWeightRegular, NSFontWeightSemibold};
use rustc_hash::FxHashMap;
use std::{cell::RefCell, ffi::c_void, path::PathBuf, ptr};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular,
    Semibold,
    Mono,
    MonoBold,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlignX {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub struct FontMetrics {
    pub ascent: f32,
    pub descent: f32,
    pub leading: f32,
    pub cap_height: f32,
    pub x_height: f32,
    /// Measured optical midpoint above baseline for CJK ideographs in this font cascade.
    pub cjk_mid: f32,
    /// Measured optical midpoint above baseline for Japanese Kana in this font cascade.
    pub kana_mid: f32,
    /// Measured optical midpoint above baseline for Korean Hangul in this font cascade.
    pub hangul_mid: f32,
    pub line_height: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Measure {
    pub width_pt: f32,
    pub height_pt: f32,
    pub ascent_pt: f32,
    pub cap_height_pt: f32,
    pub lines: usize,
}

pub enum Pixels {
    Gray(Vec<u8>),
    Rgba(Vec<u8>),
}

pub struct Rasterized {
    pub width_px: usize,
    pub height_px: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    pub content_width_pt: f32,
    pub ascent_pt: f32,
    pub cap_height_pt: f32,
    pub baseline_from_top_pt: f32,
    /// Distance downward from bitmap top to the line's optical vertical center, in points.
    pub optical_mid_from_top_pt: f32,
    pub pad_pt: f32,
    pub truncated: bool,
    pub lines: usize,
    /// Inked width of each wrapped line (trailing whitespace excluded); empty for single lines.
    pub line_widths: Vec<f32>,
    pub pixels: Pixels,
}

#[derive(Clone, Copy, Debug)]
pub struct WrapSpec {
    pub style: FontStyle,
    pub size: f32,
    pub system: bool,
    pub max_width: f32,
    pub align: AlignX,
    pub color_rgb: Option<[u8; 3]>,
    pub scale: f32,
}

#[must_use]
pub fn may_contain_color_emoji(text: &str) -> bool {
    text.chars().any(|c| {
        let u = c as u32;
        matches!(
            u,
            0x203C
                | 0x2049
                | 0x20E3
                | 0x2122
                | 0x2139
                | 0x2194..=0x21AA
                | 0x231A..=0x231B
                | 0x2328
                | 0x23CF
                | 0x23E9..=0x23FA
                | 0x24C2
                | 0x25AA..=0x25AB
                | 0x25B6
                | 0x25C0
                | 0x25FB..=0x25FE
                | 0x2600..=0x27BF
                | 0x2934..=0x2935
                | 0x2B05..=0x2B07
                | 0x2B1B..=0x2B1C
                | 0x2B50
                | 0x2B55
                | 0x3030
                | 0x303D
                | 0x3297
                | 0x3299
                | 0xFE0F
                | 0x1F000..=0x1FAFF
        )
    })
}

pub(super) const MAX_MEASURE_CACHE: usize = 4096;

struct CachedFont {
    ct: CfRef,
    attrs: CfRef,
    metrics: FontMetrics,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct LineMeasureKey {
    pub(super) text: String,
    pub(super) style: FontStyle,
    pub(super) tenths: u16,
    pub(super) system: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct WrapMeasureKey {
    pub(super) text: String,
    pub(super) style: FontStyle,
    pub(super) tenths: u16,
    pub(super) system: bool,
    pub(super) width_bits: u32,
}

pub(super) struct Cache {
    fonts: FxHashMap<(FontStyle, u16, bool), CachedFont>,
    pub(super) line_measures: FxHashMap<LineMeasureKey, Measure>,
    pub(super) wrap_measures: FxHashMap<WrapMeasureKey, Measure>,
    paragraphs: [CfRef; 3],
    pub(super) lang_zh: CfRef,
    pub(super) gray: CGColorSpaceRef,
    pub(super) rgb: CGColorSpaceRef,
    ellipsis: FxHashMap<CFDictionaryRef, CfRef>,
}

impl Drop for Cache {
    fn drop(&mut self) {
        // SAFETY: `self.gray` and `self.rgb` were created with `CGColorSpaceCreateDevice*`.
        unsafe {
            CGColorSpaceRelease(self.gray);
            CGColorSpaceRelease(self.rgb);
        }
    }
}

thread_local! {
    pub(super) static CACHE: RefCell<Cache> = RefCell::new(Cache::new());
}

impl Cache {
    fn new() -> Self {
        // SAFETY: `CGColorSpaceCreateDeviceGray` and `CGColorSpaceCreateDeviceRGB` return owned color spaces.
        let (gray, rgb) = unsafe {
            (
                CGColorSpaceCreateDeviceGray(),
                CGColorSpaceCreateDeviceRGB(),
            )
        };
        assert!(!gray.is_null(), "CGColorSpaceCreateDeviceGray failed");
        assert!(!rgb.is_null(), "CGColorSpaceCreateDeviceRGB failed");
        Self {
            fonts: FxHashMap::default(),
            line_measures: FxHashMap::default(),
            wrap_measures: FxHashMap::default(),
            paragraphs: [
                make_paragraph(AlignX::Left),
                make_paragraph(AlignX::Center),
                make_paragraph(AlignX::Right),
            ],
            lang_zh: cf_string("zh-Hans"),
            gray,
            rgb,
            ellipsis: FxHashMap::default(),
        }
    }

    pub(super) fn ellipsis(&mut self, attrs: CFDictionaryRef) -> &CfRef {
        // Each dictionary is retained by a CachedFont for this thread's lifetime.
        self.ellipsis
            .entry(attrs)
            .or_insert_with(|| create_line("…", attrs))
    }

    pub(super) fn paragraph(&self, align: AlignX) -> CTParagraphStyleRef {
        match align {
            AlignX::Left => self.paragraphs[0].as_ptr(),
            AlignX::Center => self.paragraphs[1].as_ptr(),
            AlignX::Right => self.paragraphs[2].as_ptr(),
        }
    }

    pub(super) fn font(
        &mut self,
        style: FontStyle,
        size: f32,
        system: bool,
    ) -> (CTFontRef, CFDictionaryRef, FontMetrics) {
        let tenths = (size.clamp(4.0, 200.0) * 10.0).round() as u16;
        let pt = f64::from(tenths) / 10.0;
        let lang = self.lang_zh.as_ptr();
        let gray = self.gray;
        let rgb = self.rgb;
        let entry = self
            .fonts
            .entry((style, tenths, system))
            .or_insert_with(|| {
                let ct = create_ct_font(style, pt, system);
                let attrs = make_attrs(ct.as_ptr(), lang, None);
                let metrics = read_metrics(ct.as_ptr(), attrs.as_ptr(), gray, rgb);
                CachedFont { ct, attrs, metrics }
            });
        (entry.ct.as_ptr(), entry.attrs.as_ptr(), entry.metrics)
    }
}

fn ns_to_ct(font: &Retained<NSFont>) -> CfRef {
    let ptr = Retained::as_ptr(font).cast::<c_void>();
    // SAFETY: `NSFont` is toll-free bridged to `CTFontRef`; retaining yields an owned `CFTypeRef`.
    let retained = unsafe { CFRetain(ptr) };
    CfRef::own(retained).expect("CFRetain(NSFont) returned null")
}

fn system_font(style: FontStyle, size: f64) -> Option<Retained<NSFont>> {
    // AppKit can return nil for its monospaced face during concurrent font
    // initialization. The generated non-null binding would panic at that boundary.
    // SAFETY: Both selectors accept CGFloat and NSFontWeight on the supported
    // 64-bit ABIs. objc2 retains the returned +0 object when it is not nil.
    unsafe {
        let weight = match style {
            FontStyle::Regular | FontStyle::Mono => NSFontWeightRegular,
            FontStyle::Semibold | FontStyle::MonoBold => NSFontWeightSemibold,
        };
        match style {
            FontStyle::Regular | FontStyle::Semibold => {
                msg_send![NSFont::class(), systemFontOfSize: size, weight: weight]
            }
            FontStyle::Mono | FontStyle::MonoBold => {
                msg_send![NSFont::class(), monospacedSystemFontOfSize: size, weight: weight]
            }
        }
    }
}

fn create_ct_font(style: FontStyle, size: f64, system: bool) -> CfRef {
    if system && let Some(font) = system_font(style, size) {
        return ns_to_ct(&font);
    }
    let name = match style {
        FontStyle::Regular => "HelveticaNeue",
        FontStyle::Semibold => "HelveticaNeue-Medium",
        FontStyle::Mono => "Menlo-Regular",
        FontStyle::MonoBold => "Menlo-Bold",
    };
    let cf_name = cf_string(name);
    // SAFETY: `cf_name` is a valid `CFStringRef`; null matrix requests identity transform.
    let ct = unsafe { CTFontCreateWithName(cf_name.as_ptr(), size, ptr::null()) };
    CfRef::own(ct).expect("CTFontCreateWithName returned null")
}

fn read_metrics(
    font: CTFontRef,
    attrs: CFDictionaryRef,
    gray: CGColorSpaceRef,
    rgb: CGColorSpaceRef,
) -> FontMetrics {
    // SAFETY: `font` is a valid `CTFontRef`.
    let (ascent, descent, leading, cap_height, x_height) = unsafe {
        (
            CTFontGetAscent(font) as f32,
            CTFontGetDescent(font) as f32,
            CTFontGetLeading(font) as f32,
            CTFontGetCapHeight(font) as f32,
            CTFontGetXHeight(font) as f32,
        )
    };
    let cjk_mid = measure_ink_mid_above_baseline("检查国", attrs, ascent, descent, gray, rgb)
        .unwrap_or(cap_height * 0.5);
    let kana_mid =
        measure_ink_mid_above_baseline("ボリュームと", attrs, ascent, descent, gray, rgb)
            .unwrap_or(cjk_mid);
    let hangul_mid = measure_ink_mid_above_baseline("한국볼륨", attrs, ascent, descent, gray, rgb)
        .unwrap_or(cjk_mid);
    FontMetrics {
        ascent,
        descent,
        leading,
        cap_height,
        x_height,
        cjk_mid,
        kana_mid,
        hangul_mid,
        line_height: (ascent + descent + leading).ceil().max(1.0),
    }
}

#[must_use]
pub fn font_metrics(style: FontStyle, size: f32, system: bool) -> FontMetrics {
    CACHE.with(|c| c.borrow_mut().font(style, size, system).2)
}

/// Ask macOS CoreText for the actual filesystem path and PostScript name of a named font.
/// Used to feed `egui::TextEdit` and hover tooltips without hardcoding OS font paths.
#[must_use]
pub fn resolve_font_file(name: &str) -> Option<(PathBuf, String)> {
    let cf_name = cf_string(name);
    // SAFETY: `cf_name` is a valid `CFStringRef`.
    let font = CfRef::own(unsafe { CTFontCreateWithName(cf_name.as_ptr(), 13.0, ptr::null()) })?;
    font_file_and_ps(font.as_ptr())
}

/// Ask macOS CoreText for the actual filesystem path and PostScript name of the system UI font.
#[must_use]
pub fn resolve_system_font_file(mono: bool) -> Option<(PathBuf, String)> {
    let style = if mono {
        FontStyle::Mono
    } else {
        FontStyle::Regular
    };
    let font = create_ct_font(style, 13.0, true);
    font_file_and_ps(font.as_ptr())
}

fn font_file_and_ps(font: CTFontRef) -> Option<(PathBuf, String)> {
    // SAFETY: `font` is a valid `CTFontRef` and `kCTFontURLAttribute` is a framework constant.
    unsafe {
        let url = CfRef::own(CTFontCopyAttribute(font, kCTFontURLAttribute))?;
        let path_cf = CfRef::own(CFURLCopyFileSystemPath(url.as_ptr(), POSIX_PATH_STYLE))?;
        let ps_cf = CfRef::own(CTFontCopyPostScriptName(font))?;
        let path = from_cf_string(path_cf.as_ptr());
        let ps = from_cf_string(ps_cf.as_ptr());
        if path.is_empty() {
            None
        } else {
            Some((PathBuf::from(path), ps))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_text_fallback_resolves_every_face_without_appkit() {
        for (style, expected) in [
            (FontStyle::Regular, "HelveticaNeue"),
            (FontStyle::Semibold, "HelveticaNeue-Medium"),
            (FontStyle::Mono, "Menlo-Regular"),
            (FontStyle::MonoBold, "Menlo-Bold"),
        ] {
            let ct = create_ct_font(style, 13., false);
            let (_, name) = font_file_and_ps(ct.as_ptr()).expect("fallback face");
            assert_eq!(name, expected);
            let metrics = font_metrics(style, 13., false);
            assert!(metrics.ascent > 0. && metrics.line_height >= metrics.ascent);
        }
    }
}
