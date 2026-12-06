//! Dynamic macOS CoreText-backed font setup for `egui::TextEdit` and hover tooltips.
//!
//! Main UI text renders directly through macOS CoreText (`crate::text`). For `egui::TextEdit`
//! cursor/IME geometry and built-in tooltips, we ask CoreText for the real system font files,
//! resolve the exact TTC face index by PostScript name, place `PingFang` SC ahead of built-in
//! icon/emoji fallbacks (so full-width CJK punctuation is never hijacked), and compute
//! `FontTweak` algebraically from the parsed `hhea` tables — with zero hardcoded file paths or
//! magic pixel constants.

use crate::macos::text as native;
use egui::{FontData, FontDefinitions, FontFamily, FontTweak};
use std::{fs, io, path::Path};

#[derive(Clone, Copy, Debug)]
struct SfntMetrics {
    upem: f32,
    ascent: f32,
    descent: f32,
    line_gap: f32,
}

impl SfntMetrics {
    fn ascent_ratio(self) -> f32 {
        self.ascent / self.upem
    }

    fn row_ratio(self) -> f32 {
        (self.ascent - self.descent + self.line_gap) / self.upem
    }
}

fn u16_be(bytes: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(off..off + 2)?.try_into().ok()?,
    ))
}

fn i16_be(bytes: &[u8], off: usize) -> Option<i16> {
    Some(i16::from_be_bytes(
        bytes.get(off..off + 2)?.try_into().ok()?,
    ))
}

fn u32_be(bytes: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(off..off + 4)?.try_into().ok()?,
    ))
}

fn face_offsets(data: &[u8]) -> Vec<usize> {
    if data.get(0..4) == Some(b"ttcf")
        && let Some(count) = u32_be(data, 8)
    {
        (0..count as usize)
            .filter_map(|i| u32_be(data, 12 + i * 4).map(|o| o as usize))
            .collect()
    } else {
        vec![0]
    }
}

fn face_tables(data: &[u8], face_off: usize) -> Option<Vec<([u8; 4], usize, usize)>> {
    let count = usize::from(u16_be(data, face_off + 4)?);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = face_off + 12 + i * 16;
        let tag: [u8; 4] = data.get(base..base + 4)?.try_into().ok()?;
        let offset = u32_be(data, base + 8)? as usize;
        let len = u32_be(data, base + 12)? as usize;
        out.push((tag, offset, len));
    }
    Some(out)
}

fn postscript_name(data: &[u8], name_off: usize) -> Option<String> {
    let count = usize::from(u16_be(data, name_off + 2)?);
    let storage = name_off + usize::from(u16_be(data, name_off + 4)?);
    for i in 0..count {
        let rec = name_off + 6 + i * 12;
        let platform = u16_be(data, rec)?;
        let name_id = u16_be(data, rec + 6)?;
        if name_id != 6 {
            continue;
        }
        let len = usize::from(u16_be(data, rec + 8)?);
        let off = usize::from(u16_be(data, rec + 10)?);
        let raw = data.get(storage + off..storage + off + len)?;
        if platform == 0 || platform == 3 {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            return Some(String::from_utf16_lossy(&units));
        }
        return Some(String::from_utf8_lossy(raw).into_owned());
    }
    None
}

fn parse_face(data: &[u8], index: u32) -> Option<(Option<String>, SfntMetrics, bool)> {
    let off = *face_offsets(data).get(index as usize)?;
    let tables = face_tables(data, off)?;
    let find = |tag: &[u8; 4]| tables.iter().find(|t| &t.0 == tag).map(|t| t.1);
    let head = find(b"head")?;
    let hhea = find(b"hhea")?;
    let rasterizable = find(b"glyf").is_some() || find(b"CFF ").is_some();
    let upem = f32::from(u16_be(data, head + 18)?);
    let ascent = f32::from(i16_be(data, hhea + 4)?);
    let descent = f32::from(i16_be(data, hhea + 6)?);
    let line_gap = f32::from(i16_be(data, hhea + 8)?);
    let ps = find(b"name").and_then(|n| postscript_name(data, n));
    Some((
        ps,
        SfntMetrics {
            upem,
            ascent,
            descent,
            line_gap,
        },
        rasterizable,
    ))
}

fn load_coretext_face(path: &Path, target_ps: &str) -> io::Result<Option<(FontData, SfntMetrics)>> {
    let bytes = fs::read(path)?;
    let count = face_offsets(&bytes).len();
    let mut fallback = None;
    for idx in 0..count {
        let Some((ps, metrics, rasterizable)) = parse_face(&bytes, idx as u32) else {
            continue;
        };
        if !rasterizable {
            continue;
        }
        if ps.as_deref() == Some(target_ps) {
            let mut data = FontData::from_owned(bytes);
            data.index = idx as u32;
            return Ok(Some((data, metrics)));
        }
        if fallback.is_none() {
            fallback = Some((idx as u32, metrics));
        }
    }
    Ok(fallback.map(|(index, metrics)| {
        let mut data = FontData::from_owned(bytes);
        data.index = index;
        (data, metrics)
    }))
}

fn resolve_named(candidates: &[&str]) -> io::Result<Option<(FontData, SfntMetrics)>> {
    for &name in candidates {
        if let Some((path, ps)) = native::resolve_font_file(name)
            && let Some(loaded) = load_coretext_face(&path, &ps)?
        {
            return Ok(Some(loaded));
        }
    }
    Ok(None)
}

fn resolve_primary(mono: bool) -> io::Result<Option<(FontData, SfntMetrics)>> {
    if let Some((path, ps)) = native::resolve_system_font_file(mono)
        && let Some(loaded) = load_coretext_face(&path, &ps)?
    {
        return Ok(Some(loaded));
    }
    resolve_named(if mono {
        &["Menlo-Regular"]
    } else {
        &["HelveticaNeue"]
    })
}

/// Solve `epaint`'s exact mixed-font baseline formula (`text_layout.rs`) algebraically from the
/// primary and fallback faces' `hhea` metrics so both share one baseline with zero magic numbers.
fn align_baseline(primary: SfntMetrics, fallback: SfntMetrics) -> FontTweak {
    let y_offset_factor = primary.ascent_ratio()
        - fallback.ascent_ratio()
        - 0.5 * (primary.row_ratio() - fallback.row_ratio());
    FontTweak {
        scale: 1.0,
        y_offset_factor,
        y_offset: 0.0,
    }
}

/// Install dynamically discovered macOS fonts into `egui` for `TextEdit` and tooltips.
///
/// # Panics
/// The built-in font definitions must provide both primary families.
/// # Errors
/// Reports unreadable system font files resolved by CoreText.
pub fn install(ctx: &egui::Context, system: bool) -> io::Result<()> {
    let mut fonts = FontDefinitions::default();
    let mut prop_metrics = None;

    if system {
        if let Some((data, metrics)) = resolve_primary(false)? {
            prop_metrics = Some(metrics);
            fonts.font_data.insert("SystemUI".into(), data.into());
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .insert(0, "SystemUI".into());
        }
        if let Some((data, _)) = resolve_primary(true)? {
            fonts.font_data.insert("SystemMono".into(), data.into());
            fonts
                .families
                .entry(FontFamily::Monospace)
                .or_default()
                .insert(0, "SystemMono".into());
        }
    } else if let Some(first_key) = fonts
        .families
        .get(&FontFamily::Proportional)
        .and_then(|v| v.first())
        .cloned()
        && let Some(first_data) = fonts.font_data.get(&first_key)
        && let Some((_, metrics, _)) = parse_face(first_data.font.as_ref(), first_data.index)
    {
        prop_metrics = Some(metrics);
    }

    // Resolve macOS's native Simplified Chinese UI typeface (PingFang SC) via CoreText and place
    // it immediately behind the primary font — strictly ahead of egui's built-in `emoji-icon-font`
    // so full-width CJK punctuation (`（`, `）`, `。`, `，`) is never hijacked.
    if let Some((mut cjk_data, cjk_metrics)) =
        resolve_named(&["PingFangSC-Regular", "STHeitiSC-Light", "HiraginoSansGB-W3"])?
    {
        if let Some(primary) = prop_metrics {
            cjk_data = cjk_data.tweak(align_baseline(primary, cjk_metrics));
        }
        fonts.font_data.insert("SystemCJK".into(), cjk_data.into());
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            let list = fonts.families.entry(family).or_default();
            let pos = usize::from(!list.is_empty());
            list.insert(pos, "SystemCJK".into());
        }
    }

    ctx.set_fonts(fonts);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::text as ct;

    #[test]
    fn coretext_unifies_latin_and_cjk_metrics_without_magic_tweaks() {
        for system in [true, false] {
            let latin = ct::measure_line("Ag HTTP 123", ct::FontStyle::Regular, 13.0, system);
            let han = ct::measure_line(
                "明文传输密码和文件。深度（管理员）",
                ct::FontStyle::Regular,
                13.0,
                system,
            );
            let mixed = ct::measure_line(
                "HTTP 明文传输。8,963 项结果（管理员）",
                ct::FontStyle::Regular,
                13.0,
                system,
            );
            assert!((latin.ascent_pt - han.ascent_pt).abs() < 0.01);
            assert!((latin.cap_height_pt - han.cap_height_pt).abs() < 0.01);
            if system {
                assert!((latin.height_pt - han.height_pt).abs() <= 0.5);
                assert!((mixed.height_pt - latin.height_pt).abs() <= 0.5);
            } else {
                assert!(han.height_pt <= 20.0 && mixed.height_pt <= 20.0);
            }
            let bmp = ct::rasterize_line(
                "HTTP 明文传输密码和文件。深度 I/O（管理员）",
                ct::FontStyle::Regular,
                13.0,
                system,
                None,
                None,
                2.0,
            );
            assert!(bmp.width_px > 200 && bmp.height_px > 20);
            let ct::Pixels::Gray(coverage) = bmp.pixels else {
                panic!("expected gray bitmap for CJK+Latin text");
            };
            assert!(coverage.iter().any(|&v| v > 200));
        }
    }

    #[test]
    fn egui_text_edit_cjk_sits_ahead_of_emoji_and_aligns_baseline() {
        for system in [true, false] {
            let ctx = egui::Context::default();
            install(&ctx, system).unwrap();
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(2.0);
            let mut rects = [egui::Rect::NOTHING; 3];
            drop(ctx.run(input, |ctx| {
                let paint = ctx.layer_painter(egui::LayerId::background());
                for (i, sample) in ["ABC", "简体中文", "深度（管理员）"]
                    .into_iter()
                    .enumerate()
                {
                    rects[i] = paint
                        .layout_no_wrap(
                            sample.into(),
                            egui::FontId::proportional(13.0),
                            egui::Color32::WHITE,
                        )
                        .mesh_bounds;
                }
            }));
            let [latin, han, parens] = rects;
            assert!(
                (han.center().y - latin.center().y).abs() <= 1.2,
                "system={system} latin={latin:?} han={han:?}"
            );
            assert!(
                (parens.height() - han.height()).abs() <= 1.5,
                "system={system} han={han:?} parens={parens:?}"
            );
        }
    }
}
