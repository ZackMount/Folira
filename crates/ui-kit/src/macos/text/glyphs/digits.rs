//! The same tabular face draws hundreds of changing timestamps and sizes in
//! a wide viewport. Keep CoreText's actual glyph IDs, origins and baseline.
use super::{FontStyle, Line, Run, shape_native};
use std::{cell::RefCell, collections::VecDeque};

const SAMPLE: &str = "0123456789 -:.,BKMGTPE";

struct Digits {
    reference: Line,
    glyphs: [u16; 128],
    advance: f64,
}

impl Digits {
    fn measure(size: f32, system: bool) -> Option<Self> {
        let reference = shape_native(SAMPLE, FontStyle::Mono, size, system, None)?;
        let reversed: String = SAMPLE.chars().rev().collect();
        let other = shape_native(&reversed, FontStyle::Mono, size, system, None)?;
        let [run] = reference.runs.as_slice() else {
            return None;
        };
        let [back] = other.runs.as_slice() else {
            return None;
        };
        // A font substitution, ligature or nonuniform advance requires full shaping.
        if run.font_id() != back.font_id()
            || run.ids.len() != SAMPLE.len()
            || !run.ids.iter().eq(back.ids.iter().rev())
        {
            return None;
        }
        let advance = run.positions[1].x;
        let width = (advance * SAMPLE.len() as f64) as f32;
        for line in [&reference, &other] {
            if line.width.to_bits() != width.to_bits()
                || line.runs[0]
                    .positions
                    .iter()
                    .enumerate()
                    .any(|(i, p)| (p.x - advance * i as f64).abs() > f64::EPSILON || p.y != 0.)
            {
                return None;
            }
        }
        let mut glyphs = [0; 128];
        for (b, &id) in SAMPLE.bytes().zip(&run.ids) {
            glyphs[usize::from(b)] = id;
        }
        Some(Self {
            reference,
            glyphs,
            advance,
        })
    }

    fn line(&self, text: &str, limit: Option<f32>) -> Option<Line> {
        let width = self.advance * text.len() as f64;
        if limit.is_some_and(|max| width > f64::from(max) + 0.5) {
            return None;
        }
        let run = &self.reference.runs[0];
        let mut ids = Vec::with_capacity(text.len());
        for b in text.bytes() {
            let id = *self.glyphs.get(usize::from(b))?;
            if id == 0 {
                return None;
            }
            ids.push(id);
        }
        Some(Line {
            width: width as f32,
            above_baseline: self.reference.above_baseline,
            runs: vec![Run {
                face: run.face.clone(),
                ids,
                positions: run.positions[..text.len()].to_vec(),
            }],
        })
    }
}

type Fonts = VecDeque<((u32, bool), Option<Digits>)>;
thread_local! {
    static FONTS: RefCell<Fonts> = const { RefCell::new(VecDeque::new()) };
}

pub(super) fn shape(text: &str, size: f32, system: bool, limit: Option<f32>) -> Option<Line> {
    if text.len() > SAMPLE.len() || !text.as_bytes().first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    FONTS.with_borrow_mut(|fonts| {
        let key = (size.to_bits(), system);
        if let Some((_, cached)) = fonts.iter().find(|(k, _)| *k == key) {
            return cached.as_ref()?.line(text, limit);
        }
        if fonts.len() >= 8 {
            fonts.pop_back();
        }
        let digits = Digits::measure(size, system);
        fonts.push_front((key, digits));
        fonts.front()?.1.as_ref()?.line(text, limit)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tabular_numbers_preserve_native_glyphs_width_and_offsets() {
        let mut reused = 0;
        for system in [true, false] {
            for size in [9., 10.5, 11., 12.5, 13., 14., 17.5, 21.] {
                for text in [
                    "0",
                    "123,456",
                    "3.2 MB",
                    "987.0 KB",
                    "1.4 TB",
                    "9,008,192",
                    "2026-12-29 15:58",
                    "1999-01-01 00:01",
                    "13:44:12.085631",
                    "1 GB",
                    "0.0 B",
                ] {
                    let original = shape_native(text, FontStyle::Mono, size, system, None).unwrap();
                    for limit in [
                        None,
                        Some(1.),
                        Some(original.width - 1.),
                        Some(original.width),
                        Some(200.),
                    ] {
                        let expected = shape_native(text, FontStyle::Mono, size, system, limit);
                        let candidate = shape(text, size, system, limit);
                        if limit.is_some_and(|l| original.width > l + 0.5) {
                            assert!(candidate.is_none());
                        }
                        let Some(candidate) = candidate else { continue };
                        reused += 1;
                        let expected = expected.unwrap();
                        assert_eq!(
                            expected.width.to_bits(),
                            candidate.width.to_bits(),
                            "{system} {size} {text}"
                        );
                        assert_eq!(
                            expected.above_baseline.to_bits(),
                            candidate.above_baseline.to_bits()
                        );
                        assert_eq!(expected.runs.len(), 1);
                        let a = &expected.runs[0];
                        let b = &candidate.runs[0];
                        assert_eq!(a.font_id(), b.font_id());
                        assert_eq!(
                            a.placements().collect::<Vec<_>>(),
                            b.placements().collect::<Vec<_>>(),
                            "{system} {size} {text}"
                        );
                    }
                }
            }
        }
        println!("tabular reuse {reused}");
        assert!(reused > 0);
        for text in [
            "",
            "abc",
            "1文字",
            "1.0 MiB",
            "１２",
            "1🖥️",
            "123456789012345678901234567890",
        ] {
            assert!(shape(text, 12.5, true, None).is_none());
        }
    }
}
