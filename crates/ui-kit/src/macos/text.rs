//! Native macOS CoreText + CoreGraphics text shaping, metrics, and rasterization.
//!
//! All font resolution, CJK/Latin fallback cascading, punctuation shaping, line breaking,
//! and Retina rasterization are delegated directly to macOS (`NSFont` + `CoreText` + `CoreGraphics`),
//! avoiding hardcoded system font paths, TTC face indices, or manual pixel/baseline tweaks.

use objc2::rc::Retained;
use objc2_app_kit::{NSFont, NSFontWeightRegular, NSFontWeightSemibold};
use rustc_hash::FxHashMap;
use std::{cell::RefCell, ffi::c_void, path::PathBuf, ptr};

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFAttributedStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFURLRef = *const c_void;
type CTFontRef = *const c_void;
type CTLineRef = *const c_void;
type CTFramesetterRef = *const c_void;
type CTFrameRef = *const c_void;
type CTParagraphStyleRef = *const c_void;
type CGColorSpaceRef = *const c_void;
type CGContextRef = *const c_void;
type CGPathRef = *const c_void;

const UTF8: u32 = 0x0800_0100;
const TRUNCATE_END: u32 = 1;
const POSIX_PATH_STYLE: isize = 0;
const ALIGNMENT_SPEC: u32 = 0;
const LINE_BREAK_SPEC: u32 = 6;
const BREAK_WORD_WRAP: u8 = 0;
// kCGImageAlphaPremultipliedLast (1) | kCGBitmapByteOrder32Big (0x4000) => memory order [R, G, B, A].
const BITMAP_RGBA_PREMUL: u32 = 1 | (4 << 12);

#[repr(C)]
#[derive(Clone, Copy)]
struct CFRange {
    location: isize,
    length: isize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGAffineTransform {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    tx: f64,
    ty: f64,
}

#[repr(C)]
struct CTParagraphStyleSetting {
    spec: u32,
    value_size: usize,
    value: *const c_void,
}

const IDENTITY: CGAffineTransform = CGAffineTransform {
    a: 1.0,
    b: 0.0,
    c: 0.0,
    d: 1.0,
    tx: 0.0,
    ty: 0.0,
};

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    static kCFBooleanTrue: CFTypeRef;

    fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    fn CFRelease(cf: CFTypeRef);
    fn CFStringCreateWithBytes(
        alloc: CFTypeRef,
        bytes: *const u8,
        num_bytes: isize,
        encoding: u32,
        is_external: u8,
    ) -> CFStringRef;
    fn CFStringGetLength(s: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(s: CFStringRef, buf: *mut u8, size: isize, encoding: u32) -> u8;
    fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: isize,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFAttributedStringCreate(
        alloc: CFTypeRef,
        s: CFStringRef,
        attributes: CFDictionaryRef,
    ) -> CFAttributedStringRef;
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFURLCopyFileSystemPath(url: CFURLRef, path_style: isize) -> CFStringRef;
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    static kCTFontAttributeName: CFStringRef;
    static kCTForegroundColorFromContextAttributeName: CFStringRef;
    static kCTLanguageAttributeName: CFStringRef;
    static kCTParagraphStyleAttributeName: CFStringRef;
    static kCTFontURLAttribute: CFStringRef;

    fn CTFontCreateWithName(
        name: CFStringRef,
        size: f64,
        matrix: *const CGAffineTransform,
    ) -> CTFontRef;
    fn CTFontCopyPostScriptName(font: CTFontRef) -> CFStringRef;
    fn CTFontCopyAttribute(font: CTFontRef, attribute: CFStringRef) -> CFTypeRef;
    fn CTFontGetAscent(font: CTFontRef) -> f64;
    fn CTFontGetDescent(font: CTFontRef) -> f64;
    fn CTFontGetLeading(font: CTFontRef) -> f64;
    fn CTFontGetCapHeight(font: CTFontRef) -> f64;
    fn CTFontGetXHeight(font: CTFontRef) -> f64;
    fn CTParagraphStyleCreate(
        settings: *const CTParagraphStyleSetting,
        count: usize,
    ) -> CTParagraphStyleRef;
    fn CTLineCreateWithAttributedString(attr_str: CFAttributedStringRef) -> CTLineRef;
    fn CTLineCreateTruncatedLine(
        line: CTLineRef,
        width: f64,
        truncation_type: u32,
        truncation_token: CTLineRef,
    ) -> CTLineRef;
    fn CTLineGetTypographicBounds(
        line: CTLineRef,
        ascent: *mut f64,
        descent: *mut f64,
        leading: *mut f64,
    ) -> f64;
    fn CTLineGetOffsetForStringIndex(
        line: CTLineRef,
        char_index: isize,
        secondary_offset: *mut f64,
    ) -> f64;
    fn CTLineDraw(line: CTLineRef, ctx: CGContextRef);
    fn CTFramesetterCreateWithAttributedString(attr_str: CFAttributedStringRef)
    -> CTFramesetterRef;
    fn CTFramesetterSuggestFrameSizeWithConstraints(
        framesetter: CTFramesetterRef,
        range: CFRange,
        frame_attrs: CFDictionaryRef,
        constraints: CGSize,
        fit_range: *mut CFRange,
    ) -> CGSize;
    fn CTFramesetterCreateFrame(
        framesetter: CTFramesetterRef,
        range: CFRange,
        path: CGPathRef,
        frame_attrs: CFDictionaryRef,
    ) -> CTFrameRef;
    fn CTFrameGetLines(frame: CTFrameRef) -> CFArrayRef;
    fn CTFrameDraw(frame: CTFrameRef, ctx: CGContextRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateDeviceGray() -> CGColorSpaceRef;
    fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    fn CGColorSpaceRelease(space: CGColorSpaceRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    fn CGContextRelease(ctx: CGContextRef);
    fn CGContextScaleCTM(ctx: CGContextRef, sx: f64, sy: f64);
    fn CGContextSetAllowsAntialiasing(ctx: CGContextRef, allow: bool);
    fn CGContextSetShouldAntialias(ctx: CGContextRef, should: bool);
    fn CGContextSetAllowsFontSmoothing(ctx: CGContextRef, allow: bool);
    fn CGContextSetShouldSmoothFonts(ctx: CGContextRef, should: bool);
    fn CGContextSetAllowsFontSubpixelPositioning(ctx: CGContextRef, allow: bool);
    fn CGContextSetShouldSubpixelPositionFonts(ctx: CGContextRef, should: bool);
    fn CGContextSetGrayFillColor(ctx: CGContextRef, gray: f64, alpha: f64);
    fn CGContextSetRGBFillColor(ctx: CGContextRef, r: f64, g: f64, b: f64, alpha: f64);
    fn CGContextSetTextMatrix(ctx: CGContextRef, t: CGAffineTransform);
    fn CGContextSetTextPosition(ctx: CGContextRef, x: f64, y: f64);
    fn CGPathCreateWithRect(rect: CGRect, transform: *const CGAffineTransform) -> CGPathRef;
    fn CGPathRelease(path: CGPathRef);
}

struct CfRef(CFTypeRef);

impl CfRef {
    fn own(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        // SAFETY: `CfRef` exclusively owns a retained CoreFoundation reference.
        unsafe { CFRelease(self.0) };
    }
}

fn cf_string(s: &str) -> CfRef {
    // SAFETY: `s.as_ptr()` is valid UTF-8 for `s.len()` bytes; CoreFoundation copies it.
    let ptr = unsafe {
        CFStringCreateWithBytes(
            ptr::null(),
            s.as_ptr(),
            isize::try_from(s.len()).expect("string length fits CFIndex"),
            UTF8,
            0,
        )
    };
    CfRef::own(ptr).expect("CFStringCreateWithBytes returned null")
}

fn from_cf_string(s: CFStringRef) -> String {
    // SAFETY: `s` is a valid `CFStringRef`.
    let len = unsafe { CFStringGetLength(s) };
    // SAFETY: `len` is the character count of `s`.
    let cap = unsafe { CFStringGetMaximumSizeForEncoding(len, UTF8) } + 1;
    let mut buf = vec![0u8; usize::try_from(cap.max(1)).expect("non-negative capacity")];
    // SAFETY: `buf` has `buf.len()` writable bytes for the null-terminated UTF-8 output.
    let ok = unsafe {
        CFStringGetCString(
            s,
            buf.as_mut_ptr(),
            isize::try_from(buf.len()).expect("buffer fits CFIndex"),
            UTF8,
        )
    };
    if ok == 0 {
        return String::new();
    }
    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..nul]).into_owned()
}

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
    pub pixels: Pixels,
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

const MAX_MEASURE_CACHE: usize = 4096;

struct CachedFont {
    ct: CfRef,
    attrs: CfRef,
    metrics: FontMetrics,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct LineMeasureKey {
    text: String,
    style: FontStyle,
    tenths: u16,
    system: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct WrapMeasureKey {
    text: String,
    style: FontStyle,
    tenths: u16,
    system: bool,
    width_bits: u32,
}

struct Cache {
    fonts: FxHashMap<(FontStyle, u16, bool), CachedFont>,
    line_measures: FxHashMap<LineMeasureKey, Measure>,
    wrap_measures: FxHashMap<WrapMeasureKey, Measure>,
    paragraphs: [CfRef; 3],
    lang_zh: CfRef,
    gray: CGColorSpaceRef,
    rgb: CGColorSpaceRef,
    ellipsis: CfRef,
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
    static CACHE: RefCell<Cache> = RefCell::new(Cache::new());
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
            ellipsis: cf_string("…"),
        }
    }

    fn paragraph(&self, align: AlignX) -> CTParagraphStyleRef {
        match align {
            AlignX::Left => self.paragraphs[0].as_ptr(),
            AlignX::Center => self.paragraphs[1].as_ptr(),
            AlignX::Right => self.paragraphs[2].as_ptr(),
        }
    }

    fn font(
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

fn create_ct_font(style: FontStyle, size: f64, system: bool) -> CfRef {
    if system {
        // SAFETY: `NSFontWeightRegular` and `NSFontWeightSemibold` are immutable AppKit constants,
        // and `NSFont` system constructors are safe to call without an active NSApplication loop.
        let (reg, semi) = unsafe { (NSFontWeightRegular, NSFontWeightSemibold) };
        let ns = match style {
            FontStyle::Regular => NSFont::systemFontOfSize_weight(size, reg),
            FontStyle::Semibold => NSFont::systemFontOfSize_weight(size, semi),
            FontStyle::Mono => NSFont::monospacedSystemFontOfSize_weight(size, reg),
            FontStyle::MonoBold => NSFont::monospacedSystemFontOfSize_weight(size, semi),
        };
        return ns_to_ct(&ns);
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

fn measure_ink_mid_above_baseline(
    sample: &str,
    attrs: CFDictionaryRef,
    ascent: f32,
    descent: f32,
    gray: CGColorSpaceRef,
    rgb: CGColorSpaceRef,
) -> Option<f32> {
    let scale = 2.0_f64;
    let line = create_line(sample, attrs);
    let (width, line_asc, line_desc, _) = line_bounds(line.as_ptr());
    let asc = line_asc.max(f64::from(ascent));
    let desc = line_desc.max(f64::from(descent));
    let pad_pt = 1.0_f64;
    let cols = ((width.max(1.0) + 2.0 * pad_pt) * scale).ceil().max(1.0) as usize;
    let base_from_bot_px = ((desc + pad_pt) * scale).ceil().max(1.0);
    let rows = (base_from_bot_px + ((asc + pad_pt) * scale).ceil()).max(1.0) as usize;
    let cg_baseline_y = base_from_bot_px / scale;
    let baseline_from_top_pt = (rows as f64 - base_from_bot_px) / scale;
    let pixels = render_bitmap(cols, rows, scale, gray, rgb, None, |ctx| {
        // SAFETY: `ctx` and `line` are valid CoreGraphics/CoreText handles.
        unsafe {
            CGContextSetTextPosition(ctx, pad_pt, cg_baseline_y);
            CTLineDraw(line.as_ptr(), ctx);
        }
    });
    let mid_from_top = ink_vertical_mid_pt(&pixels, cols, rows, scale)?;
    Some((baseline_from_top_pt as f32) - mid_from_top)
}

fn ink_vertical_mid_pt(pixels: &Pixels, cols: usize, rows: usize, scale: f64) -> Option<f32> {
    let (mut min_y, mut max_y) = (rows, 0usize);
    let (mut wsum, mut ywsum) = (0.0_f64, 0.0_f64);
    match pixels {
        Pixels::Gray(cov) => {
            for y in 0..rows {
                let row = &cov[y * cols..(y + 1) * cols];
                let mut row_ink = 0.0_f64;
                for &a in row {
                    if a >= 24 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                    if a > 0 {
                        row_ink += f64::from(a);
                    }
                }
                if row_ink > 0.0 {
                    wsum += row_ink;
                    ywsum += (y as f64 + 0.5) * row_ink;
                }
            }
        }
        Pixels::Rgba(rgba) => {
            for y in 0..rows {
                let row = &rgba[y * cols * 4..(y + 1) * cols * 4];
                let mut row_ink = 0.0_f64;
                for px in row.as_chunks::<4>().0 {
                    let a = px[3];
                    if a >= 24 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                    if a > 0 {
                        row_ink += f64::from(a);
                    }
                }
                if row_ink > 0.0 {
                    wsum += row_ink;
                    ywsum += (y as f64 + 0.5) * row_ink;
                }
            }
        }
    }
    (min_y <= max_y && wsum > 0.0).then(|| {
        let bbox_mid = f64::midpoint(min_y as f64, (max_y + 1) as f64);
        let centroid = ywsum / wsum;
        (f64::midpoint(bbox_mid, centroid) / scale) as f32
    })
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

fn make_attrs(font: CTFontRef, lang: CFStringRef, para: Option<CTParagraphStyleRef>) -> CfRef {
    // SAFETY: All `kCT*` and `kCF*` symbols are immutable framework constants; arrays match length.
    unsafe {
        if let Some(p) = para {
            let keys = [
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
                kCTLanguageAttributeName,
                kCTParagraphStyleAttributeName,
            ];
            let values = [font, kCFBooleanTrue, lang, p];
            let dict = CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                4,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            CfRef::own(dict).expect("CFDictionaryCreate failed")
        } else {
            let keys = [
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
                kCTLanguageAttributeName,
            ];
            let values = [font, kCFBooleanTrue, lang];
            let dict = CFDictionaryCreate(
                ptr::null(),
                keys.as_ptr(),
                values.as_ptr(),
                3,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            CfRef::own(dict).expect("CFDictionaryCreate failed")
        }
    }
}

fn make_paragraph(align: AlignX) -> CfRef {
    let align_byte: u8 = match align {
        AlignX::Left => 0,
        AlignX::Right => 1,
        AlignX::Center => 2,
    };
    let wrap_byte = BREAK_WORD_WRAP;
    let settings = [
        CTParagraphStyleSetting {
            spec: ALIGNMENT_SPEC,
            value_size: 1,
            value: (&raw const align_byte).cast(),
        },
        CTParagraphStyleSetting {
            spec: LINE_BREAK_SPEC,
            value_size: 1,
            value: (&raw const wrap_byte).cast(),
        },
    ];
    // SAFETY: `settings` points to 2 valid initialized `CTParagraphStyleSetting` entries.
    let ptr = unsafe { CTParagraphStyleCreate(settings.as_ptr(), settings.len()) };
    CfRef::own(ptr).expect("CTParagraphStyleCreate failed")
}

fn create_line(text: &str, attrs: CFDictionaryRef) -> CfRef {
    let s = cf_string(text);
    // SAFETY: `s` and `attrs` are valid CoreFoundation objects.
    let astr = CfRef::own(unsafe { CFAttributedStringCreate(ptr::null(), s.as_ptr(), attrs) })
        .expect("CFAttributedStringCreate failed");
    // SAFETY: `astr` is a valid `CFAttributedStringRef`.
    CfRef::own(unsafe { CTLineCreateWithAttributedString(astr.as_ptr()) })
        .expect("CTLineCreateWithAttributedString failed")
}

fn line_bounds(line: CTLineRef) -> (f64, f64, f64, f64) {
    let (mut asc, mut desc, mut lead) = (0.0, 0.0, 0.0);
    // SAFETY: `line` is a valid `CTLineRef` and all three output pointers are writable.
    let width =
        unsafe { CTLineGetTypographicBounds(line, &raw mut asc, &raw mut desc, &raw mut lead) };
    (width, asc, desc, lead)
}

fn empty_rasterized(metrics: FontMetrics) -> Rasterized {
    Rasterized {
        width_px: 0,
        height_px: 0,
        width_pt: 0.0,
        height_pt: metrics.line_height,
        content_width_pt: 0.0,
        ascent_pt: metrics.ascent,
        cap_height_pt: metrics.cap_height,
        baseline_from_top_pt: metrics.ascent,
        optical_mid_from_top_pt: metrics.ascent - metrics.cap_height * 0.5,
        pad_pt: 0.0,
        truncated: false,
        lines: 0,
        pixels: Pixels::Gray(Vec::new()),
    }
}

fn render_bitmap(
    cols: usize,
    rows: usize,
    scale: f64,
    gray: CGColorSpaceRef,
    rgb_space: CGColorSpaceRef,
    color_rgb: Option<[u8; 3]>,
    draw: impl FnOnce(CGContextRef),
) -> Pixels {
    if let Some([r, g, b]) = color_rgb {
        let mut rgba = vec![0u8; cols * rows * 4];
        // SAFETY: `rgba` holds `cols * rows * 4` premultiplied RGBA8 bytes matching `CGBitmapContextCreate`.
        unsafe {
            let ctx = CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                cols,
                rows,
                8,
                cols * 4,
                rgb_space,
                BITMAP_RGBA_PREMUL,
            );
            assert!(!ctx.is_null(), "RGBA CGBitmapContextCreate failed");
            CGContextScaleCTM(ctx, scale, scale);
            CGContextSetAllowsAntialiasing(ctx, true);
            CGContextSetShouldAntialias(ctx, true);
            CGContextSetAllowsFontSmoothing(ctx, false);
            CGContextSetShouldSmoothFonts(ctx, false);
            CGContextSetAllowsFontSubpixelPositioning(ctx, true);
            CGContextSetShouldSubpixelPositionFonts(ctx, true);
            CGContextSetRGBFillColor(
                ctx,
                f64::from(r) / 255.0,
                f64::from(g) / 255.0,
                f64::from(b) / 255.0,
                1.0,
            );
            CGContextSetTextMatrix(ctx, IDENTITY);
            draw(ctx);
            CGContextRelease(ctx);
        }
        return Pixels::Rgba(rgba);
    }
    let mut coverage = vec![0u8; cols * rows];
    // SAFETY: `coverage` holds `cols * rows` 8-bit grayscale samples matching `CGBitmapContextCreate`.
    unsafe {
        let ctx = CGBitmapContextCreate(coverage.as_mut_ptr().cast(), cols, rows, 8, cols, gray, 0);
        assert!(!ctx.is_null(), "CGBitmapContextCreate failed");
        CGContextScaleCTM(ctx, scale, scale);
        CGContextSetAllowsAntialiasing(ctx, true);
        CGContextSetShouldAntialias(ctx, true);
        CGContextSetAllowsFontSmoothing(ctx, false);
        CGContextSetShouldSmoothFonts(ctx, false);
        CGContextSetAllowsFontSubpixelPositioning(ctx, true);
        CGContextSetShouldSubpixelPositionFonts(ctx, true);
        CGContextSetGrayFillColor(ctx, 1.0, 1.0);
        CGContextSetTextMatrix(ctx, IDENTITY);
        draw(ctx);
        CGContextRelease(ctx);
    }
    Pixels::Gray(coverage)
}

#[must_use]
pub fn font_metrics(style: FontStyle, size: f32, system: bool) -> FontMetrics {
    CACHE.with(|c| c.borrow_mut().font(style, size, system).2)
}

#[must_use]
pub fn measure_line(text: &str, style: FontStyle, size: f32, system: bool) -> Measure {
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (_, attrs, metrics) = cache.font(style, size, system);
        if text.is_empty() {
            return Measure {
                width_pt: 0.0,
                height_pt: metrics.line_height,
                ascent_pt: metrics.ascent,
                cap_height_pt: metrics.cap_height,
                lines: 0,
            };
        }
        let tenths = (size.clamp(4.0, 200.0) * 10.0).round() as u16;
        let key = LineMeasureKey {
            text: text.to_owned(),
            style,
            tenths,
            system,
        };
        if let Some(&hit) = cache.line_measures.get(&key) {
            return hit;
        }
        let line = create_line(text, attrs);
        let (width, asc, desc, _) = line_bounds(line.as_ptr());
        let h = ((asc.max(f64::from(metrics.ascent)) + desc.max(f64::from(metrics.descent)))
            as f32)
            .ceil()
            .max(metrics.line_height);
        let measured = Measure {
            width_pt: (width as f32).max(0.0),
            height_pt: h,
            ascent_pt: metrics.ascent,
            cap_height_pt: metrics.cap_height,
            lines: 1,
        };
        if cache.line_measures.len() >= MAX_MEASURE_CACHE {
            cache.line_measures.clear();
        }
        cache.line_measures.insert(key, measured);
        measured
    })
}

/// Measure wrapped text bounds using macOS `CTFramesetter`.
///
/// # Panics
/// Panics only if `CoreText` fails to allocate a framesetter or frame.
#[must_use]
pub fn measure_wrap(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    max_width: f32,
) -> Measure {
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (font, _, metrics) = cache.font(style, size, system);
        if text.is_empty() {
            return Measure {
                width_pt: 0.0,
                height_pt: metrics.line_height,
                ascent_pt: metrics.ascent,
                cap_height_pt: metrics.cap_height,
                lines: 0,
            };
        }
        let tenths = (size.clamp(4.0, 200.0) * 10.0).round() as u16;
        let clamped_w = max_width.max(1.0);
        let key = WrapMeasureKey {
            text: text.to_owned(),
            style,
            tenths,
            system,
            width_bits: clamped_w.round().to_bits(),
        };
        if let Some(&hit) = cache.wrap_measures.get(&key) {
            return hit;
        }
        let s = cf_string(text);
        let para = cache.paragraph(AlignX::Left);
        let attrs = make_attrs(font, cache.lang_zh.as_ptr(), Some(para));
        // SAFETY: CoreFoundation handles are valid for the duration of these calls.
        let (fit, lines) = unsafe {
            let astr = CfRef::own(CFAttributedStringCreate(
                ptr::null(),
                s.as_ptr(),
                attrs.as_ptr(),
            ))
            .expect("CFAttributedStringCreate failed");
            let fs = CfRef::own(CTFramesetterCreateWithAttributedString(astr.as_ptr()))
                .expect("CTFramesetterCreateWithAttributedString failed");
            let fit = CTFramesetterSuggestFrameSizeWithConstraints(
                fs.as_ptr(),
                CFRange {
                    location: 0,
                    length: 0,
                },
                ptr::null(),
                CGSize {
                    width: f64::from(clamped_w),
                    height: 16384.0,
                },
                ptr::null_mut(),
            );
            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: fit.width.ceil().max(1.0),
                    height: fit.height.ceil().max(f64::from(metrics.line_height)),
                },
            };
            let path = CGPathCreateWithRect(rect, ptr::null());
            let frame = CfRef::own(CTFramesetterCreateFrame(
                fs.as_ptr(),
                CFRange {
                    location: 0,
                    length: 0,
                },
                path,
                ptr::null(),
            ))
            .expect("CTFramesetterCreateFrame failed");
            let count = CFArrayGetCount(CTFrameGetLines(frame.as_ptr()));
            CGPathRelease(path);
            (fit, usize::try_from(count.max(0)).expect("line count"))
        };
        let measured = Measure {
            width_pt: (fit.width as f32).ceil().min(clamped_w),
            height_pt: (fit.height as f32).ceil().max(metrics.line_height),
            ascent_pt: metrics.ascent,
            cap_height_pt: metrics.cap_height,
            lines,
        };
        if cache.wrap_measures.len() >= MAX_MEASURE_CACHE {
            cache.wrap_measures.clear();
        }
        cache.wrap_measures.insert(key, measured);
        measured
    })
}

fn truncate_line(
    raw_line: CfRef,
    limit: f32,
    attrs: CFDictionaryRef,
    ellipsis: CFStringRef,
) -> CfRef {
    // SAFETY: `ellipsis`, `attrs`, and `raw_line` are valid CoreFoundation/CoreText refs.
    unsafe {
        let tok_astr = CfRef::own(CFAttributedStringCreate(ptr::null(), ellipsis, attrs))
            .expect("ellipsis attributed string");
        let token =
            CfRef::own(CTLineCreateWithAttributedString(tok_astr.as_ptr())).expect("ellipsis line");
        CfRef::own(CTLineCreateTruncatedLine(
            raw_line.as_ptr(),
            f64::from(limit.max(1.0)),
            TRUNCATE_END,
            token.as_ptr(),
        ))
        .unwrap_or(raw_line)
    }
}

/// Rasterize a single line into an 8-bit grayscale bitmap via `CoreText`.
///
/// # Panics
/// Panics only if `CoreText` or `CoreGraphics` fails to allocate the bitmap context.
#[must_use]
pub fn rasterize_line(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    truncate_width: Option<f32>,
    color_rgb: Option<[u8; 3]>,
    scale: f32,
) -> Rasterized {
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (_, attrs, metrics) = cache.font(style, size, system);
        let scale = f64::from(scale.clamp(1.0, 4.0));
        if text.is_empty() {
            return empty_rasterized(metrics);
        }
        let raw_line = create_line(text, attrs);
        let (raw_width, _, _, _) = line_bounds(raw_line.as_ptr());
        let mut truncated = false;
        let line = if let Some(limit) = truncate_width
            && raw_width > f64::from(limit) + 0.5
        {
            truncated = true;
            truncate_line(raw_line, limit, attrs, cache.ellipsis.as_ptr())
        } else {
            raw_line
        };

        let (width, line_asc, line_desc, _) = line_bounds(line.as_ptr());
        let asc = line_asc.max(f64::from(metrics.ascent));
        let desc = line_desc.max(f64::from(metrics.descent));
        let pad_pt = 1.0_f64;
        let content_w = width.max(0.0);
        let cols = ((content_w + 2.0 * pad_pt) * scale).ceil().max(1.0) as usize;
        // CoreText floors vertical text baselines to integer device pixels inside CGBitmapContext.
        // Snap `cg_baseline_y` explicitly onto the pixel grid and report the identical top offset
        // so rasterized text never drifts downward by up to 1 physical pixel relative to icons.
        let base_from_bot_px = ((desc + pad_pt) * scale).ceil().max(1.0);
        let rows = (base_from_bot_px + ((asc + pad_pt) * scale).ceil()).max(1.0) as usize;
        let width_pt = cols as f64 / scale;
        let height_pt = rows as f64 / scale;
        let cg_baseline_y = base_from_bot_px / scale;
        let baseline_from_top_pt = (rows as f64 - base_from_bot_px) / scale;
        let pixels = render_bitmap(cols, rows, scale, cache.gray, cache.rgb, color_rgb, |ctx| {
            // SAFETY: `ctx` and `line` are valid CoreGraphics/CoreText handles.
            unsafe {
                CGContextSetTextPosition(ctx, pad_pt, cg_baseline_y);
                CTLineDraw(line.as_ptr(), ctx);
            }
        });
        let optical_mid_from_top_pt = line_optical_mid_from_top(
            text,
            &pixels,
            cols,
            rows,
            scale,
            baseline_from_top_pt as f32,
            metrics,
        );

        Rasterized {
            width_px: cols,
            height_px: rows,
            width_pt: width_pt as f32,
            height_pt: height_pt as f32,
            content_width_pt: content_w as f32,
            ascent_pt: asc as f32,
            cap_height_pt: metrics.cap_height,
            baseline_from_top_pt: baseline_from_top_pt as f32,
            optical_mid_from_top_pt,
            pad_pt: pad_pt as f32,
            truncated,
            lines: 1,
            pixels,
        }
    })
}

fn is_han(c: char) -> bool {
    matches!(c as u32, 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF)
}

fn is_kana(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30FF)
}

fn is_hangul(c: char) -> bool {
    matches!(c as u32, 0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF)
}

/// Compute a script-aware optical vertical center (downward from bitmap top in points) so
/// icons align pixel-accurately across Latin, CJK, Kana, Hangul, and standalone symbols (`/`)
/// while keeping sibling text labels within the same script on one steady baseline.
fn line_optical_mid_from_top(
    text: &str,
    pixels: &Pixels,
    cols: usize,
    rows: usize,
    scale: f64,
    baseline_from_top_pt: f32,
    metrics: FontMetrics,
) -> f32 {
    if !text.chars().any(char::is_alphanumeric)
        && let Some(ink_mid) = ink_vertical_mid_pt(pixels, cols, rows, scale)
    {
        return ink_mid;
    }
    let has_han = text.chars().any(is_han);
    let has_kana = text.chars().any(is_kana);
    let has_hangul = text.chars().any(is_hangul);
    let mid_above_baseline = if has_han {
        metrics.cjk_mid
    } else if has_kana {
        metrics.kana_mid
    } else if has_hangul {
        metrics.hangul_mid
    } else if text.chars().any(char::is_lowercase) {
        // Mixed-case Latin (en/de/es/fr) visual mass lies between cap-height and x-height;
        // using `(cap + x) / 4` centers words like "Inspector", "Deutsch", and "Français"
        // optically against SF Symbols while keeping all mixed-case labels on one steady baseline.
        f32::midpoint(metrics.cap_height, metrics.x_height) * 0.5
    } else {
        metrics.cap_height * 0.5
    };
    baseline_from_top_pt - mid_above_baseline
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

/// Rasterize multi-line wrapped text into an 8-bit grayscale or premultiplied RGBA bitmap via `CTFramesetter`.
///
/// # Panics
/// Panics only if `CoreText` or `CoreGraphics` fails to allocate the frame or bitmap context.
#[must_use]
pub fn rasterize_wrap(text: &str, spec: WrapSpec) -> Rasterized {
    let WrapSpec {
        style,
        size,
        system,
        max_width,
        align,
        color_rgb,
        scale,
    } = spec;
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (font, _, metrics) = cache.font(style, size, system);
        let scale = f64::from(scale.clamp(1.0, 4.0));
        if text.is_empty() {
            return empty_rasterized(metrics);
        }

        let s = cf_string(text);
        let para = cache.paragraph(align);
        let attrs = make_attrs(font, cache.lang_zh.as_ptr(), Some(para));
        let constraint_w = f64::from(max_width.max(1.0));
        let pad_pt = 1.0_f64;

        // SAFETY: All CoreFoundation/CoreText/CoreGraphics objects are created and released in scope.
        unsafe {
            let astr = CfRef::own(CFAttributedStringCreate(
                ptr::null(),
                s.as_ptr(),
                attrs.as_ptr(),
            ))
            .expect("CFAttributedStringCreate failed");
            let fs = CfRef::own(CTFramesetterCreateWithAttributedString(astr.as_ptr()))
                .expect("CTFramesetterCreateWithAttributedString failed");
            let fit = CTFramesetterSuggestFrameSizeWithConstraints(
                fs.as_ptr(),
                CFRange {
                    location: 0,
                    length: 0,
                },
                ptr::null(),
                CGSize {
                    width: constraint_w,
                    height: 16384.0,
                },
                ptr::null_mut(),
            );
            let frame_w = match align {
                AlignX::Left => fit.width.ceil().min(constraint_w).max(1.0),
                AlignX::Center | AlignX::Right => constraint_w.ceil().max(1.0),
            };
            let frame_h = fit.height.ceil().max(f64::from(metrics.line_height));
            let cols = ((frame_w + 2.0 * pad_pt) * scale).ceil().max(1.0) as usize;
            let rows = ((frame_h + 2.0 * pad_pt) * scale).ceil().max(1.0) as usize;
            let path = CGPathCreateWithRect(
                CGRect {
                    origin: CGPoint {
                        x: pad_pt,
                        y: pad_pt,
                    },
                    size: CGSize {
                        width: frame_w,
                        height: frame_h,
                    },
                },
                ptr::null(),
            );
            let frame = CfRef::own(CTFramesetterCreateFrame(
                fs.as_ptr(),
                CFRange {
                    location: 0,
                    length: 0,
                },
                path,
                ptr::null(),
            ))
            .expect("CTFramesetterCreateFrame failed");
            let lines = usize::try_from(CFArrayGetCount(CTFrameGetLines(frame.as_ptr())).max(0))
                .expect("line count");
            let pixels =
                render_bitmap(cols, rows, scale, cache.gray, cache.rgb, color_rgb, |ctx| {
                    CTFrameDraw(frame.as_ptr(), ctx);
                });
            CGPathRelease(path);

            Rasterized {
                width_px: cols,
                height_px: rows,
                width_pt: (cols as f64 / scale) as f32,
                height_pt: (rows as f64 / scale) as f32,
                content_width_pt: (fit.width as f32).min(max_width.max(1.0)),
                ascent_pt: metrics.ascent,
                cap_height_pt: metrics.cap_height,
                baseline_from_top_pt: (pad_pt as f32) + metrics.ascent,
                optical_mid_from_top_pt: (pad_pt as f32) + metrics.ascent
                    - metrics.cap_height * 0.5,
                pad_pt: pad_pt as f32,
                truncated: false,
                lines,
                pixels,
            }
        }
    })
}

/// Returns horizontal `(start_x, end_x)` spans in points for UTF-8 byte ranges on a single line.
#[must_use]
pub fn highlight_spans(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    ranges: &[std::ops::Range<usize>],
) -> Vec<(f32, f32)> {
    if text.is_empty() || ranges.is_empty() {
        return Vec::new();
    }
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (_, attrs, _) = cache.font(style, size, system);
        let line = create_line(text, attrs);
        ranges
            .iter()
            .filter_map(|range| {
                let start_b = range.start.min(text.len());
                let end_b = range.end.min(text.len());
                if start_b >= end_b
                    || !text.is_char_boundary(start_b)
                    || !text.is_char_boundary(end_b)
                {
                    return None;
                }
                let start_u16 = text[..start_b].encode_utf16().count().cast_signed();
                let end_u16 = text[..end_b].encode_utf16().count().cast_signed();
                // SAFETY: `line` is valid and indices are within UTF-16 code unit bounds.
                let (x0, x1) = unsafe {
                    (
                        CTLineGetOffsetForStringIndex(line.as_ptr(), start_u16, ptr::null_mut()),
                        CTLineGetOffsetForStringIndex(line.as_ptr(), end_u16, ptr::null_mut()),
                    )
                };
                Some((x0 as f32, x1 as f32))
            })
            .collect()
    })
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
