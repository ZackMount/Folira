use super::ffi::{
    CFArrayGetCount, CFAttributedStringCreate, CFRange, CGPathCreateWithRect, CGPathRelease,
    CGPoint, CGRect, CGSize, CTFrameGetLines, CTFramesetterCreateFrame,
    CTFramesetterCreateWithAttributedString, CTFramesetterSuggestFrameSizeWithConstraints,
    CTLineGetOffsetForStringIndex, CfRef, cf_string, create_line, line_bounds, make_attrs,
};
use super::fonts::{
    AlignX, CACHE, FontStyle, LineMeasureKey, MAX_MEASURE_CACHE, Measure, WrapMeasureKey,
};
use std::ptr;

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
