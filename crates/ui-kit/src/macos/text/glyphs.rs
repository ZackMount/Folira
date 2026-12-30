//! Keep CoreText shaping and truncation for rapidly changing table rows.
//! Only the small coverage masks are shared across different lines.
mod digits;

use super::{
    ffi::{
        CFArrayGetCount, CFArrayGetValueAtIndex, CFDictionaryGetValue, CFEqual, CFRange, CFRetain,
        CGPoint, CTFontDrawGlyphs, CTFontGetBoundingRectsForGlyphs, CTFontRef, CTLineGetGlyphRuns,
        CTRunGetAttributes, CTRunGetGlyphCount, CTRunGetGlyphs, CTRunGetPositions, CTRunGetStatus,
        CfRef, create_line, kCTFontAttributeName, line_bounds,
    },
    fonts::{CACHE, FontStyle, Pixels},
    raster::{optical_midpoint, render_bitmap, truncate_line},
};
use std::{
    ptr,
    sync::atomic::{AtomicU64, Ordering},
    sync::{Arc, Mutex},
};

struct Face {
    id: u64,
    font: CfRef,
}

// SAFETY: Face owns a retained, immutable CTFont. CoreText permits concurrent
// font access. No CTLine, CTRun or drawing context leaves the shaping thread.
unsafe impl Send for Face {}
// SAFETY: Shared use only passes this immutable CTFont to CoreText. Bitmap
// contexts and layout objects are local to each operation.
unsafe impl Sync for Face {}

// Font fallback (e.g. Latin + Han) is decided separately per run. A
// pointer alone is not a key: CoreText can recycle it after a line drops.
fn face(font: CTFontRef) -> Arc<Face> {
    static FACES: Mutex<Vec<Arc<Face>>> = Mutex::new(Vec::new());
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let mut faces = FACES.lock().expect("shaping fonts");
    for f in faces.iter() {
        // SAFETY: the line owns the run font and Face retains its CTFont.
        if f.font.as_ptr() == font || unsafe { CFEqual(f.font.as_ptr(), font) != 0 } {
            return Arc::clone(f);
        }
    }
    // SAFETY: font is non-null and borrowed from a live CTRun.
    // The retained reference is released once by CfRef.
    let font = CfRef::own(unsafe { CFRetain(font) }).expect("retained run font");
    let entry = Arc::new(Face {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        font,
    });
    if faces.len() >= 64 {
        faces.remove(0);
    }
    faces.push(Arc::clone(&entry));
    entry
}

pub(crate) struct Run {
    face: Arc<Face>,
    ids: Vec<u16>,
    positions: Vec<CGPoint>,
}

pub(crate) struct Line {
    pub width: f32,
    pub above_baseline: f32,
    pub runs: Vec<Run>,
}

pub(crate) struct Mask {
    pub size: [usize; 2],
    pub origin: [f32; 2],
    pub alpha: Vec<u8>,
}

impl Run {
    pub fn font_id(&self) -> u64 {
        self.face.id
    }
    pub fn placements(&self) -> impl Iterator<Item = (u16, f32, f32)> {
        self.ids
            .iter()
            .copied()
            .zip(&self.positions)
            .map(|(g, p)| (g, p.x as f32, p.y as f32))
    }
    pub fn mask(&self, id: u16, scale: f32, phase: f32) -> Option<Mask> {
        let font = self.face.font.as_ptr();
        let scale = f64::from(scale);
        let phase = f64::from(phase);
        // SAFETY: this retained horizontal CTFont owns the glyph; count 1 reads
        // one CGGlyph (u16). The union rect is returned by value.
        let bounds =
            unsafe { CTFontGetBoundingRectsForGlyphs(font, 1, &raw const id, ptr::null_mut(), 1) };
        if bounds.size.width <= 0. || bounds.size.height <= 0. {
            return None;
        }
        let x = (bounds.origin.x * scale + phase).floor() - 1.;
        let y = (bounds.origin.y * scale).floor() - 1.;
        let width =
            (((bounds.origin.x + bounds.size.width) * scale + phase).ceil() - x + 1.) as usize;
        let height = (((bounds.origin.y + bounds.size.height) * scale).ceil() - y + 1.) as usize;
        let point = CGPoint {
            x: (phase - x) / scale,
            y: -y / scale,
        };
        let pixels = CACHE.with_borrow(|c| {
            render_bitmap(width, height, scale, c.gray, c.rgb, None, |context| {
                // SAFETY: the context is live for the duration of this call, and
                // the glyph and position arrays have exactly one element each.
                unsafe {
                    CTFontDrawGlyphs(font, &raw const id, &raw const point, 1, context);
                }
            })
        });
        let Pixels::Gray(alpha) = pixels else {
            unreachable!("monochrome glyph")
        };
        Some(Mask {
            size: [width, height],
            origin: [x as f32, -y as f32 - height as f32],
            alpha,
        })
    }
}

pub(crate) fn shape(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    limit: Option<f32>,
) -> Option<Line> {
    if style == FontStyle::Mono
        && let Some(line) = digits::shape(text, size, system, limit)
    {
        return Some(line);
    }
    shape_native(text, style, size, system, limit)
}

fn shape_native(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    limit: Option<f32>,
) -> Option<Line> {
    shape_measured(text, style, size, system, limit, |_| {})
}

// Highlight positions refer to the full label, even when the painted line
// ends in an ellipsis. Extract them before truncation on the shaping thread.
pub(crate) struct Measured {
    pub line: Line,
    pub spans: Vec<(f32, f32)>,
}

pub(crate) fn shape_matched(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    limit: Option<f32>,
    ranges: &[std::ops::Range<usize>],
) -> Option<Measured> {
    let mut spans = Vec::new();
    let line = shape_measured(text, style, size, system, limit, |original| {
        if super::highlight::cacheable(text, ranges) {
            spans = super::highlight::offsets(text, original, ranges);
        }
    })?;
    Some(Measured { line, spans })
}

fn shape_measured(
    text: &str,
    style: FontStyle,
    size: f32,
    system: bool,
    limit: Option<f32>,
    measure: impl FnOnce(&CfRef),
) -> Option<Line> {
    let (line, width, metrics) = CACHE.with_borrow_mut(|cache| {
        let (_, attrs, metrics) = cache.font(style, size, system);
        let original = create_line(text, attrs);
        measure(&original);
        let original_width = line_bounds(original.as_ptr()).0;
        if let Some(width) = limit
            && original_width > f64::from(width) + 0.5
        {
            let line = truncate_line(&original, width, cache.ellipsis(attrs))?;
            let clipped = line_bounds(line.as_ptr()).0;
            Some((line, clipped as f32, metrics))
        } else {
            Some((original, original_width as f32, metrics))
        }
    })?;
    let mut runs = Vec::new();
    // SAFETY: line retains the array, runs and attribute dictionaries throughout
    // iteration. The array length bounds each CFIndex and CTRun supplies both
    // buffers' exact lengths. CGGlyph is UInt16, CGPoint is two CGFloat (f64).
    unsafe {
        let array = CTLineGetGlyphRuns(line.as_ptr());
        for index in 0..CFArrayGetCount(array) {
            let run = CFArrayGetValueAtIndex(array, index);
            if CTRunGetStatus(run) & 4 != 0 {
                return None;
            }
            let count = CTRunGetGlyphCount(run);
            if count == 0 {
                continue;
            }
            let font = CFDictionaryGetValue(CTRunGetAttributes(run), kCTFontAttributeName);
            if font.is_null() {
                return None;
            }
            let range = CFRange {
                location: 0,
                length: count,
            };
            let mut ids = vec![0; count as usize];
            let mut positions = vec![CGPoint { x: 0., y: 0. }; count as usize];
            CTRunGetGlyphs(run, range, ids.as_mut_ptr());
            CTRunGetPositions(run, range, positions.as_mut_ptr());
            runs.push(Run {
                face: face(font),
                ids,
                positions,
            });
        }
    }
    Some(Line {
        width,
        above_baseline: optical_midpoint(text, metrics),
        runs,
    })
}

// Keep indexing and UI work on separate pools. A queue of large sorts must
// never block a frame that only needs a handful of visible labels.
pub(crate) fn shape_batch<T, R: Send>(items: &[T], shape_one: fn(&T) -> R) -> Option<Vec<R>>
where
    T: Sync + std::panic::RefUnwindSafe,
{
    use rayon::prelude::*;
    static POOL: std::sync::OnceLock<Option<rayon::ThreadPool>> = std::sync::OnceLock::new();
    let pool = POOL
        .get_or_init(|| {
            // Leave CPU capacity for the index and render threads. Long mixed-script
            // rows can occupy the shaping pool for most of a high-refresh frame.
            let workers = match std::thread::available_parallelism() {
                Ok(n) => n.get().div_ceil(2).clamp(2, 8),
                Err(error) => {
                    eprintln!("Unable to query CPU count for text layout: {error}");
                    4
                }
            };
            match rayon::ThreadPoolBuilder::new()
                .num_threads(workers)
                .thread_name(|i| format!("Folira text {i}"))
                .build()
            {
                Ok(pool) => Some(pool),
                Err(error) => {
                    eprintln!("Falling back to serial text layout: {error}");
                    None
                }
            }
        })
        .as_ref()?;
    Some(pool.install(|| {
        items
            .par_iter()
            .with_min_len(2)
            .map(|key| objc2::rc::autoreleasepool(|_| shape_one(key)))
            .collect()
    }))
}
