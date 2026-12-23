use super::fonts::AlignX;
use std::{ffi::c_void, ptr};

pub(super) type CFTypeRef = *const c_void;
pub(super) type CFStringRef = *const c_void;
pub(super) type CFDictionaryRef = *const c_void;
pub(super) type CFAttributedStringRef = *const c_void;
pub(super) type CFArrayRef = *const c_void;
pub(super) type CFURLRef = *const c_void;
pub(super) type CTFontRef = *const c_void;
pub(super) type CTLineRef = *const c_void;
pub(super) type CTFramesetterRef = *const c_void;
pub(super) type CTFrameRef = *const c_void;
pub(super) type CTParagraphStyleRef = *const c_void;
pub(super) type CGColorSpaceRef = *const c_void;
pub(super) type CGContextRef = *const c_void;
pub(super) type CGPathRef = *const c_void;

pub(super) const UTF8: u32 = 0x0800_0100;
pub(super) const TRUNCATE_END: u32 = 1;
pub(super) const POSIX_PATH_STYLE: isize = 0;
const ALIGNMENT_SPEC: u32 = 0;
const LINE_BREAK_SPEC: u32 = 6;
const BREAK_WORD_WRAP: u8 = 0;
// kCGImageAlphaPremultipliedLast (1) | kCGBitmapByteOrder32Big (0x4000) => memory order [R, G, B, A].
pub(super) const BITMAP_RGBA_PREMUL: u32 = 1 | (4 << 12);

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CFRange {
    pub(super) location: isize,
    pub(super) length: isize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CGPoint {
    pub(super) x: f64,
    pub(super) y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CGSize {
    pub(super) width: f64,
    pub(super) height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CGRect {
    pub(super) origin: CGPoint,
    pub(super) size: CGSize,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct CGAffineTransform {
    pub(super) a: f64,
    pub(super) b: f64,
    pub(super) c: f64,
    pub(super) d: f64,
    pub(super) tx: f64,
    pub(super) ty: f64,
}

#[repr(C)]
pub(super) struct CTParagraphStyleSetting {
    spec: u32,
    value_size: usize,
    value: *const c_void,
}

pub(super) const IDENTITY: CGAffineTransform = CGAffineTransform {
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

    pub(super) fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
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
    pub(super) fn CFAttributedStringCreate(
        alloc: CFTypeRef,
        s: CFStringRef,
        attributes: CFDictionaryRef,
    ) -> CFAttributedStringRef;
    pub(super) fn CFArrayGetCount(array: CFArrayRef) -> isize;
    pub(super) fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    pub(super) fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    pub(super) fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: isize) -> *const c_void;
    pub(super) fn CFURLCopyFileSystemPath(url: CFURLRef, path_style: isize) -> CFStringRef;
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    pub(super) static kCTFontAttributeName: CFStringRef;
    static kCTForegroundColorFromContextAttributeName: CFStringRef;
    static kCTLanguageAttributeName: CFStringRef;
    static kCTParagraphStyleAttributeName: CFStringRef;
    pub(super) static kCTFontURLAttribute: CFStringRef;

    pub(super) fn CTFontCreateWithName(
        name: CFStringRef,
        size: f64,
        matrix: *const CGAffineTransform,
    ) -> CTFontRef;
    pub(super) fn CTFontCopyPostScriptName(font: CTFontRef) -> CFStringRef;
    pub(super) fn CTFontCopyAttribute(font: CTFontRef, attribute: CFStringRef) -> CFTypeRef;
    pub(super) fn CTFontGetAscent(font: CTFontRef) -> f64;
    pub(super) fn CTFontGetDescent(font: CTFontRef) -> f64;
    pub(super) fn CTFontGetLeading(font: CTFontRef) -> f64;
    pub(super) fn CTFontGetCapHeight(font: CTFontRef) -> f64;
    pub(super) fn CTFontGetXHeight(font: CTFontRef) -> f64;
    fn CTParagraphStyleCreate(
        settings: *const CTParagraphStyleSetting,
        count: usize,
    ) -> CTParagraphStyleRef;
    pub(super) fn CTLineCreateWithAttributedString(attr_str: CFAttributedStringRef) -> CTLineRef;
    pub(super) fn CTLineGetGlyphRuns(line: CTLineRef) -> CFArrayRef;
    pub(super) fn CTRunGetAttributes(run: CFTypeRef) -> CFDictionaryRef;
    pub(super) fn CTRunGetStatus(run: CFTypeRef) -> u32;
    pub(super) fn CTRunGetGlyphCount(run: CFTypeRef) -> isize;
    pub(super) fn CTRunGetGlyphs(run: CFTypeRef, range: CFRange, glyphs: *mut u16);
    pub(super) fn CTRunGetPositions(run: CFTypeRef, range: CFRange, points: *mut CGPoint);
    pub(super) fn CTFontGetBoundingRectsForGlyphs(
        font: CTFontRef,
        orientation: u32,
        glyphs: *const u16,
        boxes: *mut CGRect,
        count: isize,
    ) -> CGRect;
    pub(super) fn CTFontDrawGlyphs(
        font: CTFontRef,
        glyphs: *const u16,
        points: *const CGPoint,
        count: usize,
        context: CGContextRef,
    );
    pub(super) fn CTLineCreateTruncatedLine(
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
    pub(super) fn CTLineGetOffsetForStringIndex(
        line: CTLineRef,
        char_index: isize,
        secondary_offset: *mut f64,
    ) -> f64;
    pub(super) fn CTLineGetStringRange(line: CTLineRef) -> CFRange;
    pub(super) fn CTLineDraw(line: CTLineRef, ctx: CGContextRef);
    pub(super) fn CTLineGetTrailingWhitespaceWidth(line: CTLineRef) -> f64;
    pub(super) fn CTFramesetterCreateWithAttributedString(
        attr_str: CFAttributedStringRef,
    ) -> CTFramesetterRef;
    pub(super) fn CTFramesetterSuggestFrameSizeWithConstraints(
        framesetter: CTFramesetterRef,
        range: CFRange,
        frame_attrs: CFDictionaryRef,
        constraints: CGSize,
        fit_range: *mut CFRange,
    ) -> CGSize;
    pub(super) fn CTFramesetterCreateFrame(
        framesetter: CTFramesetterRef,
        range: CFRange,
        path: CGPathRef,
        frame_attrs: CFDictionaryRef,
    ) -> CTFrameRef;
    pub(super) fn CTFrameGetLines(frame: CTFrameRef) -> CFArrayRef;
    pub(super) fn CTFrameGetLineOrigins(frame: CTFrameRef, range: CFRange, origins: *mut CGPoint);
    pub(super) fn CTFrameDraw(frame: CTFrameRef, ctx: CGContextRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub(super) fn CGColorSpaceCreateDeviceGray() -> CGColorSpaceRef;
    pub(super) fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
    pub(super) fn CGColorSpaceRelease(space: CGColorSpaceRef);
    pub(super) fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CGColorSpaceRef,
        bitmap_info: u32,
    ) -> CGContextRef;
    pub(super) fn CGContextRelease(ctx: CGContextRef);
    pub(super) fn CGContextScaleCTM(ctx: CGContextRef, sx: f64, sy: f64);
    pub(super) fn CGContextSetAllowsAntialiasing(ctx: CGContextRef, allow: bool);
    pub(super) fn CGContextSetShouldAntialias(ctx: CGContextRef, should: bool);
    pub(super) fn CGContextSetAllowsFontSmoothing(ctx: CGContextRef, allow: bool);
    pub(super) fn CGContextSetShouldSmoothFonts(ctx: CGContextRef, should: bool);
    pub(super) fn CGContextSetAllowsFontSubpixelPositioning(ctx: CGContextRef, allow: bool);
    pub(super) fn CGContextSetShouldSubpixelPositionFonts(ctx: CGContextRef, should: bool);
    pub(super) fn CGContextSetGrayFillColor(ctx: CGContextRef, gray: f64, alpha: f64);
    pub(super) fn CGContextSetRGBFillColor(ctx: CGContextRef, r: f64, g: f64, b: f64, alpha: f64);
    pub(super) fn CGContextSetTextMatrix(ctx: CGContextRef, t: CGAffineTransform);
    pub(super) fn CGContextSetTextPosition(ctx: CGContextRef, x: f64, y: f64);
    pub(super) fn CGPathCreateWithRect(
        rect: CGRect,
        transform: *const CGAffineTransform,
    ) -> CGPathRef;
    pub(super) fn CGPathRelease(path: CGPathRef);
}

pub(super) struct CfRef(CFTypeRef);

impl CfRef {
    pub(super) fn own(ptr: CFTypeRef) -> Option<Self> {
        if ptr.is_null() { None } else { Some(Self(ptr)) }
    }

    pub(super) fn as_ptr(&self) -> CFTypeRef {
        self.0
    }
}

impl Drop for CfRef {
    fn drop(&mut self) {
        // SAFETY: `CfRef` exclusively owns a retained CoreFoundation reference.
        unsafe { CFRelease(self.0) };
    }
}

pub(super) fn cf_string(s: &str) -> CfRef {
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

pub(super) fn from_cf_string(s: CFStringRef) -> String {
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

pub(super) fn make_attrs(
    font: CTFontRef,
    lang: CFStringRef,
    para: Option<CTParagraphStyleRef>,
) -> CfRef {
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

pub(super) fn make_paragraph(align: AlignX) -> CfRef {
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

pub(super) fn create_line(text: &str, attrs: CFDictionaryRef) -> CfRef {
    let s = cf_string(text);
    // SAFETY: `s` and `attrs` are valid CoreFoundation objects.
    let astr = CfRef::own(unsafe { CFAttributedStringCreate(ptr::null(), s.as_ptr(), attrs) })
        .expect("CFAttributedStringCreate failed");
    // SAFETY: `astr` is a valid `CFAttributedStringRef`.
    CfRef::own(unsafe { CTLineCreateWithAttributedString(astr.as_ptr()) })
        .expect("CTLineCreateWithAttributedString failed")
}

pub(super) fn line_bounds(line: CTLineRef) -> (f64, f64, f64, f64) {
    let (mut asc, mut desc, mut lead) = (0.0, 0.0, 0.0);
    // SAFETY: `line` is a valid `CTLineRef` and all three output pointers are writable.
    let width =
        unsafe { CTLineGetTypographicBounds(line, &raw mut asc, &raw mut desc, &raw mut lead) };
    (width, asc, desc, lead)
}
