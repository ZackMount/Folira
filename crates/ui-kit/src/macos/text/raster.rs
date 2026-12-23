use super::ffi::{
    BITMAP_RGBA_PREMUL, CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef,
    CFAttributedStringCreate, CFDictionaryRef, CFRange, CFStringRef, CGBitmapContextCreate,
    CGColorSpaceRef, CGContextRef, CGContextRelease, CGContextScaleCTM,
    CGContextSetAllowsAntialiasing, CGContextSetAllowsFontSmoothing,
    CGContextSetAllowsFontSubpixelPositioning, CGContextSetGrayFillColor, CGContextSetRGBFillColor,
    CGContextSetShouldAntialias, CGContextSetShouldSmoothFonts,
    CGContextSetShouldSubpixelPositionFonts, CGContextSetTextMatrix, CGContextSetTextPosition,
    CGPathCreateWithRect, CGPathRelease, CGPoint, CGRect, CGSize, CTFrameDraw, CTFrameGetLines,
    CTFramesetterCreateFrame, CTFramesetterCreateWithAttributedString,
    CTFramesetterSuggestFrameSizeWithConstraints, CTLineCreateTruncatedLine,
    CTLineCreateWithAttributedString, CTLineDraw, CTLineGetTrailingWhitespaceWidth, CfRef,
    IDENTITY, TRUNCATE_END, cf_string, create_line, line_bounds, make_attrs,
};
use super::fonts::{AlignX, CACHE, FontMetrics, FontStyle, Pixels, Rasterized, WrapSpec};
use std::ptr;

pub(super) fn measure_ink_mid_above_baseline(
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
        line_widths: Vec::new(),
        pixels: Pixels::Gray(Vec::new()),
    }
}

pub(super) fn render_bitmap(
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

pub(super) fn truncate_line(
    raw_line: &CfRef,
    limit: f32,
    attrs: CFDictionaryRef,
    ellipsis: CFStringRef,
) -> Option<CfRef> {
    // SAFETY: `ellipsis`, `attrs`, and `raw_line` are valid CoreFoundation/CoreText refs.
    unsafe {
        let tok_astr = CfRef::own(CFAttributedStringCreate(ptr::null(), ellipsis, attrs))
            .expect("ellipsis attributed string");
        let token =
            CfRef::own(CTLineCreateWithAttributedString(tok_astr.as_ptr())).expect("ellipsis line");
        CfRef::own(CTLineCreateTruncatedLine(
            raw_line.as_ptr(),
            f64::from(limit),
            TRUNCATE_END,
            token.as_ptr(),
        ))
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
            // CoreText returns NULL when `limit` is narrower than the ellipsis token itself;
            // never fall back to the untruncated line, which would spill across adjacent cells.
            if limit <= 0.0 {
                let mut empty = empty_rasterized(metrics);
                empty.truncated = true;
                return empty;
            }
            let Some(line) = truncate_line(&raw_line, limit, attrs, cache.ellipsis.as_ptr()) else {
                let mut empty = empty_rasterized(metrics);
                empty.truncated = true;
                return empty;
            };
            line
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
            line_widths: Vec::new(),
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
    baseline_from_top_pt - optical_midpoint(text, metrics)
}

pub(super) fn optical_midpoint(text: &str, metrics: FontMetrics) -> f32 {
    let has_han = text.chars().any(is_han);
    let has_kana = text.chars().any(is_kana);
    let has_hangul = text.chars().any(is_hangul);
    if has_han {
        metrics.cjk_mid
    } else if has_kana {
        metrics.kana_mid
    } else if has_hangul {
        metrics.hangul_mid
    } else if text.chars().any(char::is_lowercase) {
        // Mixed-case Latin (en/de/es/fr) visual mass lies between cap-height and x-height;
        // using `(cap + x) / 4` centers words like "Inspector", "Deutsch", and "Français"
        // optically inside buttons/tabs while path strips use explicit shared-baseline alignment.
        f32::midpoint(metrics.cap_height, metrics.x_height) * 0.5
    } else {
        metrics.cap_height * 0.5
    }
}

/// Inked width of every line in a `CTFrame` line array (trailing whitespace excluded).
fn inked_line_widths(line_array: CFArrayRef, max_width: f32) -> Vec<f32> {
    // SAFETY: `line_array` comes from `CTFrameGetLines` on a frame the caller keeps alive, and
    // every index below its count holds a valid `CTLineRef`.
    unsafe {
        (0..CFArrayGetCount(line_array).max(0))
            .map(|i| {
                let line = CFArrayGetValueAtIndex(line_array, i);
                let inked = line_bounds(line).0 - CTLineGetTrailingWhitespaceWidth(line);
                (inked.max(0.) as f32).min(max_width.max(1.0))
            })
            .collect()
    }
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
            let line_widths = inked_line_widths(CTFrameGetLines(frame.as_ptr()), max_width);
            let lines = line_widths.len();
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
                line_widths,
                pixels,
            }
        }
    })
}
