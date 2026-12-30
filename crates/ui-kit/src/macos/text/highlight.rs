use super::{
    ffi::{CTLineGetOffsetForStringIndex, CfRef, create_line},
    fonts::{CACHE, FontStyle},
};
use crate::text_cache::TextCache;
use std::{cell::RefCell, ops::Range, ptr, rc::Rc};
#[cfg(test)]
mod tests;

// Store only logical offsets. The painter applies the current clip, tint
// and display scale. No CTLine or texture outlives its original context.
const MAX_HIGHLIGHTS: usize = 512;
struct Highlight {
    font: (FontStyle, u32, bool),
    ranges: Box<[Range<usize>]>,
    spans: Vec<(f32, f32)>,
}

#[derive(Default)]
struct Highlights {
    entries: TextCache<Rc<str>, Highlight>,
}

thread_local! {
    static HIGHLIGHTS: RefCell<Highlights> = RefCell::default();
}

pub(crate) fn begin_batch() {
    HIGHLIGHTS.with_borrow_mut(|cache| cache.entries.begin_batch());
}

pub(crate) fn visible(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    ranges: &[Range<usize>],
) -> bool {
    HIGHLIGHTS.with_borrow(|cache| {
        cache.entries.visible(text).is_some_and(|hit| {
            hit.font == (style, size.to_bits(), system) && hit.ranges.as_ref() == ranges
        })
    })
}

/// Returns horizontal `(start_x, end_x)` spans in points for UTF-8 byte ranges on a single line.
#[must_use]
pub fn highlight_spans(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    ranges: &[Range<usize>],
) -> Vec<(f32, f32)> {
    if text.is_empty() || ranges.is_empty() {
        return Vec::new();
    }
    // Long paths and unusually dense match sets still render in full, but
    // shouldn't displace the short labels shared by adjacent scroll frames.
    if !cacheable(text, ranges) {
        return layout_highlights(text, style, size, system, ranges);
    }
    HIGHLIGHTS.with_borrow_mut(|cache| {
        let font = (style, size.to_bits(), system);
        if let Some(hit) = cache.entries.get(text)
            && hit.font == font
            && hit.ranges.as_ref() == ranges
        {
            return hit.spans.clone();
        }
        let spans = layout_highlights(text, style, size, system, ranges);
        cache.insert(text, font, ranges, spans.clone());
        spans
    })
}

pub(crate) fn remember(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    ranges: &[Range<usize>],
    spans: Vec<(f32, f32)>,
) {
    if cacheable(text, ranges) {
        HIGHLIGHTS.with_borrow_mut(|cache| {
            cache.insert(text, (style, size.to_bits(), system), ranges, spans);
        });
    }
}
pub(crate) fn cacheable(text: &str, ranges: &[Range<usize>]) -> bool {
    !ranges.is_empty() && text.len() <= 1024 && ranges.len() <= 16
}

impl Highlights {
    fn insert(
        &mut self,
        text: &str,
        font: (FontStyle, u32, bool),
        ranges: &[Range<usize>],
        spans: Vec<(f32, f32)>,
    ) {
        let entry = Highlight {
            font,
            ranges: ranges.into(),
            spans,
        };
        self.entries.insert(Rc::<str>::from(text), entry);
        if self.entries.len() > MAX_HIGHLIGHTS {
            self.entries.evict();
        }
    }
}

fn layout_highlights(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    ranges: &[Range<usize>],
) -> Vec<(f32, f32)> {
    CACHE.with(|c| {
        let mut cache = c.borrow_mut();
        let (_, attrs, _) = cache.font(style, size, system);
        let line = create_line(text, attrs);
        offsets(text, &line, ranges)
    })
}
pub(super) fn offsets(text: &str, line: &CfRef, ranges: &[Range<usize>]) -> Vec<(f32, f32)> {
    let ascii = text.is_ascii();
    let (mut byte, mut unit) = (0, 0_usize);
    let mut utf16 = |offset: usize| {
        if ascii {
            return offset.cast_signed();
        }
        // Scanner ranges normally arrive in order. Rewind for an
        // overlapping or unsorted caller without changing its output order.
        if offset < byte {
            (byte, unit) = (0, 0);
        }
        unit += text[byte..offset].encode_utf16().count();
        byte = offset;
        unit.cast_signed()
    };
    ranges
        .iter()
        .filter_map(|range| {
            let start_b = range.start.min(text.len());
            let end_b = range.end.min(text.len());
            if start_b >= end_b || !text.is_char_boundary(start_b) || !text.is_char_boundary(end_b)
            {
                return None;
            }
            let start_u16 = utf16(start_b);
            let end_u16 = utf16(end_b);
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
}
