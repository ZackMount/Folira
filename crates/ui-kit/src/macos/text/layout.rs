use super::ffi::{
    CFArrayGetCount, CFArrayGetValueAtIndex, CFAttributedStringCreate, CFRange,
    CGPathCreateWithRect, CGPathRelease, CGPoint, CGRect, CGSize, CTFrameGetLineOrigins,
    CTFrameGetLines, CTFramesetterCreateFrame, CTFramesetterCreateWithAttributedString,
    CTFramesetterSuggestFrameSizeWithConstraints, CTLineGetOffsetForStringIndex,
    CTLineGetStringRange, CTLineRef, CfRef, cf_string, create_line, line_bounds, make_attrs,
};
use super::fonts::{
    AlignX, CACHE, FontStyle, LineMeasureKey, MAX_MEASURE_CACHE, Measure, WrapMeasureKey,
};
use std::ptr;

/// Horizontal advance span of one visible grapheme/character cluster inside a rasterized text quad.
#[derive(Clone, Debug)]
pub struct CharBox {
    /// UTF-8 byte start inside the source text string.
    pub byte_start: usize,
    /// UTF-8 byte end (exclusive) inside the source text string.
    pub byte_end: usize,
    /// Left horizontal offset in points from the text quad's left edge.
    pub x0: f32,
    /// Right horizontal offset in points from the text quad's left edge.
    pub x1: f32,
}

/// Measured line band and per-character boxes inside a rasterized single-line or wrapped text quad.
#[derive(Clone, Debug)]
pub struct MeasuredLine {
    /// Top vertical boundary in points from the text quad's top edge.
    pub y0: f32,
    /// Bottom vertical boundary in points from the text quad's top edge.
    pub y1: f32,
    /// Baseline vertical offset in points from the text quad's top edge.
    pub baseline_y: f32,
    /// Character clusters ordered left-to-right on this line.
    pub chars: Vec<CharBox>,
}

/// Parameters for [`measure_char_lines`].
#[derive(Clone, Copy, Debug)]
pub struct CharLinesSpec {
    pub style: FontStyle,
    pub size: f32,
    pub system: bool,
    pub pad_pt: f32,
    pub quad_height: f32,
    /// Single-line baseline from quad top (used when `wrap` is `None`).
    pub line_baseline_y: f32,
    /// `(max_width, align)` matching `rasterize_wrap`, or `None` for single-line `rasterize_line`.
    pub wrap: Option<(f32, AlignX)>,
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

fn collect_char_u16_spans(text: &str) -> Vec<(usize, usize, isize, isize)> {
    let mut out = Vec::with_capacity(text.len());
    let mut u16_pos = 0isize;
    for (byte_start, ch) in text.char_indices() {
        let byte_end = byte_start + ch.len_utf8();
        let len16 = ch.len_utf16().cast_signed();
        out.push((byte_start, byte_end, u16_pos, u16_pos + len16));
        u16_pos += len16;
    }
    out
}

/// SAFETY: `line` must be a valid `CTLineRef` shaped from `text`.
unsafe fn extract_line_chars(
    text: &str,
    spans: &[(usize, usize, isize, isize)],
    line: CTLineRef,
    line_x0: f64,
    u16_range: CFRange,
) -> Option<Vec<CharBox>> {
    let range_start = u16_range.location;
    let range_end = range_start.saturating_add(u16_range.length);
    let mut chars: Vec<CharBox> = Vec::new();
    for &(byte_start, byte_end, u16_start, u16_end) in spans {
        if u16_end <= range_start {
            continue;
        }
        if u16_start >= range_end {
            break;
        }
        if matches!(&text[byte_start..byte_end], "\n" | "\r") {
            continue;
        }
        // SAFETY: `line` is valid per caller invariant and indices fall within `text`'s UTF-16 length.
        let (off0, off1) = unsafe {
            (
                CTLineGetOffsetForStringIndex(line, u16_start, ptr::null_mut()),
                CTLineGetOffsetForStringIndex(line, u16_end, ptr::null_mut()),
            )
        };
        if off1 < off0 - 0.01 {
            return None;
        }
        let x0 = (line_x0 + off0) as f32;
        let x1 = (line_x0 + off1) as f32;
        if x1 - x0 <= 0.01 {
            if let Some(prev) = chars.last_mut() {
                prev.byte_end = byte_end;
                prev.x1 = prev.x1.max(x1);
            }
        } else {
            chars.push(CharBox {
                byte_start,
                byte_end,
                x0,
                x1,
            });
        }
    }
    Some(chars)
}

/// Measure per-line vertical bands and per-character horizontal boxes inside a rasterized
/// CoreText quad (single-line or wrapped). Returns `None` for bidirectional/RTL lines that cannot
/// be monotonically sliced left-to-right.
///
/// # Panics
/// Panics only if `CoreText` fails to allocate a framesetter or frame.
#[must_use]
pub fn measure_char_lines(text: &str, spec: CharLinesSpec) -> Option<Vec<MeasuredLine>> {
    if text.is_empty() || spec.quad_height <= 0.0 {
        return Some(Vec::new());
    }
    let spans = collect_char_u16_spans(text);
    let total_u16 = spans.last().map_or(0, |s| s.3);
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let Some((max_width, align)) = spec.wrap else {
            let (_, attrs, _) = cache.font(spec.style, spec.size, spec.system);
            let line = create_line(text, attrs);
            let range = CFRange {
                location: 0,
                length: total_u16,
            };
            // SAFETY: `line` was created from `text` directly above.
            let chars = unsafe {
                extract_line_chars(text, &spans, line.as_ptr(), f64::from(spec.pad_pt), range)?
            };
            return Some(vec![MeasuredLine {
                y0: 0.0,
                y1: spec.quad_height,
                baseline_y: spec.line_baseline_y,
                chars,
            }]);
        };

        let (font, _, metrics) = cache.font(spec.style, spec.size, spec.system);
        let para = cache.paragraph(align);
        let attrs = make_attrs(font, cache.lang_zh.as_ptr(), Some(para));
        measure_wrapped_char_lines(
            text,
            &spans,
            attrs.as_ptr(),
            metrics.line_height,
            max_width,
            align,
            spec,
        )
    })
}

fn measure_wrapped_char_lines(
    text: &str,
    spans: &[(usize, usize, isize, isize)],
    attrs: super::ffi::CFDictionaryRef,
    line_height: f32,
    max_width: f32,
    align: AlignX,
    spec: CharLinesSpec,
) -> Option<Vec<MeasuredLine>> {
    let s = cf_string(text);
    let constraint_w = f64::from(max_width.max(1.0));
    let pad_pt = f64::from(spec.pad_pt);

    // SAFETY: All CoreFoundation/CoreText/CoreGraphics objects stay valid and are released here.
    unsafe {
        let astr = CfRef::own(CFAttributedStringCreate(ptr::null(), s.as_ptr(), attrs))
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
        let frame_h = fit.height.ceil().max(f64::from(line_height));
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
        CGPathRelease(path);

        let line_arr = CTFrameGetLines(frame.as_ptr());
        let count = CFArrayGetCount(line_arr).max(0);
        let n = usize::try_from(count).expect("line count");
        if n == 0 {
            return Some(Vec::new());
        }
        let mut origins = vec![CGPoint { x: 0.0, y: 0.0 }; n];
        CTFrameGetLineOrigins(
            frame.as_ptr(),
            CFRange {
                location: 0,
                length: 0,
            },
            origins.as_mut_ptr(),
        );

        let mut raw = Vec::with_capacity(n);
        for (i, origin) in origins.iter().enumerate() {
            let line = CFArrayGetValueAtIndex(line_arr, i.cast_signed());
            let range = CTLineGetStringRange(line);
            let (_, asc, desc, _) = line_bounds(line);
            let baseline_y = (f64::from(spec.quad_height) - (pad_pt + origin.y)) as f32;
            let chars = extract_line_chars(text, spans, line, pad_pt + origin.x, range)?;
            raw.push((baseline_y, asc as f32, desc as f32, chars));
        }
        Some(assign_vertical_bands(raw, spec.quad_height))
    }
}

fn assign_vertical_bands(
    raw: Vec<(f32, f32, f32, Vec<CharBox>)>,
    quad_height: f32,
) -> Vec<MeasuredLine> {
    let n = raw.len();
    let mut splits = Vec::with_capacity(n.saturating_sub(1));
    for i in 0..n.saturating_sub(1) {
        let (base_a, _, desc_a, _) = &raw[i];
        let (base_b, asc_b, _, _) = &raw[i + 1];
        let mid = f32::midpoint(base_a + desc_a, base_b - asc_b);
        let lo = base_a.min(*base_b);
        let hi = base_a.max(*base_b);
        splits.push(mid.clamp(lo, hi).clamp(0.0, quad_height));
    }
    raw.into_iter()
        .enumerate()
        .map(|(i, (baseline_y, _, _, chars))| MeasuredLine {
            y0: if i == 0 { 0.0 } else { splits[i - 1] },
            y1: if i + 1 == n { quad_height } else { splits[i] },
            baseline_y,
            chars,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{CharLinesSpec, measure_char_lines};
    use crate::macos::text::{AlignX, FontStyle, Pixels, WrapSpec, rasterize_wrap};

    #[test]
    fn measure_char_lines_aligns_with_rasterized_multiline_wrap_ink() {
        let text = "AAAABBBBCCCC\nDDDDEEEEFFFF";
        let scale = 2.0_f32;
        let max_width = 240.0_f32;
        let raster = rasterize_wrap(
            text,
            WrapSpec {
                style: FontStyle::Mono,
                size: 13.0,
                system: false,
                max_width,
                align: AlignX::Left,
                color_rgb: None,
                scale,
            },
        );
        let lines = measure_char_lines(
            text,
            CharLinesSpec {
                style: FontStyle::Mono,
                size: 13.0,
                system: false,
                pad_pt: raster.pad_pt,
                quad_height: raster.height_pt,
                line_baseline_y: raster.baseline_from_top_pt,
                wrap: Some((max_width, AlignX::Left)),
            },
        )
        .expect("LTR wrap lines");
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].chars.len(), 12);
        assert_eq!(lines[1].chars.len(), 12);
        assert!(lines[0].y0.abs() < 1e-4 && (lines[0].y1 - lines[1].y0).abs() < 1e-4);
        assert!((lines[1].y1 - raster.height_pt).abs() < 0.01);

        let Pixels::Gray(cov) = raster.pixels else {
            panic!("expected grayscale bitmap");
        };
        let band_ink = |y0: f32, y1: f32, x0: f32, x1: f32| -> usize {
            let py0 = ((y0 * scale).floor().max(0.0) as usize).min(raster.height_px);
            let py1 = ((y1 * scale).ceil().max(0.0) as usize).min(raster.height_px);
            let px0 = ((x0 * scale).floor().max(0.0) as usize).min(raster.width_px);
            let px1 = ((x1 * scale).ceil().max(0.0) as usize).min(raster.width_px);
            let mut n = 0usize;
            for py in py0..py1 {
                for px in px0..px1 {
                    if cov[py * raster.width_px + px] >= 32 {
                        n += 1;
                    }
                }
            }
            n
        };
        // Both line bands and their individual first/last character boxes must contain real ink.
        for line in &lines {
            let first = &line.chars[0];
            let last = line.chars.last().expect("last char");
            assert!(
                band_ink(line.y0, line.y1, first.x0, first.x1) > 10,
                "first char box missed ink: {first:?} in {line:?}"
            );
            assert!(
                band_ink(line.y0, line.y1, last.x0, last.x1) > 10,
                "last char box missed ink: {last:?} in {line:?}"
            );
        }
        // Horizontal split between line 0 and line 1 must sit in clean whitespace (zero ink row).
        let split_row = (lines[0].y1 * scale).round() as usize;
        let split_ink = (0..raster.width_px)
            .filter(|&px| cov[split_row * raster.width_px + px] >= 32)
            .count();
        assert_eq!(
            split_ink, 0,
            "line split y={} cut through glyph ink ({split_ink} px)",
            lines[0].y1
        );
    }
}
