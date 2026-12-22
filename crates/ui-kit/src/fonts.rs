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
use rustc_hash::FxHashMap;
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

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

#[derive(Clone, Copy)]
struct TableRecord {
    tag: [u8; 4],
    checksum: u32,
    offset: u32,
    len: u32,
}

fn read_exact_at(file: &mut File, offset: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

fn parse_metrics_from_tables(head: &[u8], hhea: &[u8]) -> Option<SfntMetrics> {
    let upem = f32::from(u16_be(head, 18)?);
    let ascent = f32::from(i16_be(hhea, 4)?);
    let descent = f32::from(i16_be(hhea, 6)?);
    let line_gap = f32::from(i16_be(hhea, 8)?);
    Some(SfntMetrics {
        upem,
        ascent,
        descent,
        line_gap,
    })
}

fn read_face_directory(file: &mut File, face_off: u64) -> io::Result<([u8; 12], Vec<TableRecord>)> {
    file.seek(SeekFrom::Start(face_off))?;
    let mut header = [0u8; 12];
    file.read_exact(&mut header)?;
    let count = usize::from(u16::from_be_bytes([header[4], header[5]]));
    let mut raw = vec![0u8; count * 16];
    file.read_exact(&mut raw)?;
    let mut records = Vec::with_capacity(count);
    for chunk in raw.as_chunks::<16>().0 {
        records.push(TableRecord {
            tag: [chunk[0], chunk[1], chunk[2], chunk[3]],
            checksum: u32::from_be_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]),
            offset: u32::from_be_bytes([chunk[8], chunk[9], chunk[10], chunk[11]]),
            len: u32::from_be_bytes([chunk[12], chunk[13], chunk[14], chunk[15]]),
        });
    }
    Ok((header, records))
}

fn extract_ttc_face(
    file: &mut File,
    header: [u8; 12],
    records: &[TableRecord],
) -> io::Result<Vec<u8>> {
    let dir_size = 12 + records.len() * 16;
    let total_size: usize = dir_size
        + records
            .iter()
            .map(|r| (r.len as usize + 3) & !3)
            .sum::<usize>();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&header);

    let mut next_off = u32::try_from(dir_size).map_err(io::Error::other)?;
    let mut head_new_off = None;
    for rec in records {
        if &rec.tag == b"head" {
            head_new_off = Some(next_off as usize);
        }
        out.extend_from_slice(&rec.tag);
        out.extend_from_slice(&rec.checksum.to_be_bytes());
        out.extend_from_slice(&next_off.to_be_bytes());
        out.extend_from_slice(&rec.len.to_be_bytes());
        let padded = (rec.len + 3) & !3;
        next_off = next_off.checked_add(padded).ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidData, "font table offset overflow")
        })?;
    }

    for rec in records {
        let start = out.len();
        let len = rec.len as usize;
        out.resize(start + len, 0);
        file.seek(SeekFrom::Start(u64::from(rec.offset)))?;
        file.read_exact(&mut out[start..start + len])?;
        let pad = (4 - (len & 3)) & 3;
        out.resize(start + len + pad, 0);
    }

    if let Some(head_off) = head_new_off
        && head_off + 12 <= out.len()
    {
        out[head_off + 8..head_off + 12].fill(0);
        let sum = out
            .as_chunks::<4>()
            .0
            .iter()
            .fold(0u32, |acc, w| acc.wrapping_add(u32::from_be_bytes(*w)));
        let adj = 0xB1B0_AFBAu32.wrapping_sub(sum);
        out[head_off + 8..head_off + 12].copy_from_slice(&adj.to_be_bytes());
    }

    Ok(out)
}

fn read_single_face_bytes(
    path: &Path,
    target_ps: &str,
) -> io::Result<Option<(Vec<u8>, SfntMetrics)>> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 12];
    file.read_exact(&mut magic)?;
    if &magic[0..4] != b"ttcf" {
        let bytes = fs::read(path)?;
        return Ok(parse_face(&bytes, 0)
            .filter(|(_, _, rasterizable)| *rasterizable)
            .map(|(_, metrics, _)| (bytes, metrics)));
    }
    let count = u32::from_be_bytes([magic[8], magic[9], magic[10], magic[11]]) as usize;
    let mut raw_offsets = vec![0u8; count * 4];
    file.read_exact(&mut raw_offsets)?;
    let offsets: Vec<u64> = raw_offsets
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u64::from(u32::from_be_bytes(*c)))
        .collect();

    let mut fallback = None;
    for off in offsets {
        let (header, records) = read_face_directory(&mut file, off)?;
        let find = |tag: &[u8; 4]| records.iter().find(|r| &r.tag == tag).copied();
        let rasterizable = find(b"glyf").is_some() || find(b"CFF ").is_some();
        let (Some(head_rec), Some(hhea_rec)) = (find(b"head"), find(b"hhea")) else {
            continue;
        };
        if !rasterizable || head_rec.len < 20 || hhea_rec.len < 10 {
            continue;
        }
        let head = read_exact_at(&mut file, u64::from(head_rec.offset), 20)?;
        let hhea = read_exact_at(&mut file, u64::from(hhea_rec.offset), 10)?;
        let Some(metrics) = parse_metrics_from_tables(&head, &hhea) else {
            continue;
        };
        let ps = match find(b"name") {
            Some(name_rec) => {
                let name_bytes =
                    read_exact_at(&mut file, u64::from(name_rec.offset), name_rec.len as usize)?;
                postscript_name(&name_bytes, 0)
            }
            None => None,
        };
        if ps.as_deref() == Some(target_ps) {
            let sfnt = extract_ttc_face(&mut file, header, &records)?;
            return Ok(Some((sfnt, metrics)));
        }
        if fallback.is_none() {
            fallback = Some((header, records, metrics));
        }
    }
    match fallback {
        Some((header, records, metrics)) => {
            let sfnt = extract_ttc_face(&mut file, header, &records)?;
            Ok(Some((sfnt, metrics)))
        }
        None => Ok(None),
    }
}

type FontCacheMap = FxHashMap<(PathBuf, String), (&'static [u8], SfntMetrics)>;

fn font_cache() -> &'static Mutex<FontCacheMap> {
    static CACHE: OnceLock<Mutex<FontCacheMap>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(FxHashMap::default()))
}

fn load_coretext_face(path: &Path, target_ps: &str) -> io::Result<Option<(FontData, SfntMetrics)>> {
    let key = (path.to_path_buf(), target_ps.to_owned());
    if let Some(&(slice, metrics)) = font_cache().lock().expect("font cache").get(&key) {
        return Ok(Some((FontData::from_static(slice), metrics)));
    }
    let Some((bytes, metrics)) = read_single_face_bytes(path, target_ps)? else {
        return Ok(None);
    };
    // Cache extracted single-face bytes once per process so `epaint` borrows them via
    // `ab_glyph::FontRef` instead of cloning the full font buffer on every `FontDefinitions` load.
    let slice: &'static [u8] = Box::leak(bytes.into_boxed_slice());
    font_cache()
        .lock()
        .expect("font cache")
        .insert(key, (slice, metrics));
    Ok(Some((FontData::from_static(slice), metrics)))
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum Hangul {
    Requested,
    Installed,
    Unavailable,
}

fn hangul_id() -> egui::Id {
    egui::Id::new("ui-input-hangul")
}

/// CoreText automatically cascades to a Hangul face, but editable egui text
/// needs that face explicitly. Request it only on first use, outside painting.
pub fn request_input_glyphs(ctx: &egui::Context, sample: &str) {
    let hangul = |ch| matches!(ch, '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{a960}'..='\u{a97f}' | '\u{ac00}'..='\u{d7ff}');
    if sample.is_ascii() || !sample.chars().any(hangul) {
        return;
    }
    if ctx.data_mut(|d| {
        if d.get_temp::<Hangul>(hangul_id()).is_some() {
            return false;
        }
        d.insert_temp(hangul_id(), Hangul::Requested);
        true
    }) {
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

#[must_use]
pub fn input_fonts_pending(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Hangul>(hangul_id())) == Some(Hangul::Requested)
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

    if matches!(
        ctx.data(|d| d.get_temp::<Hangul>(hangul_id())),
        Some(Hangul::Requested | Hangul::Installed)
    ) {
        ctx.data_mut(|d| d.insert_temp(hangul_id(), Hangul::Unavailable));
        if let Some((mut data, metrics)) =
            resolve_named(&["AppleSDGothicNeo-Regular", "AppleGothic"])?
        {
            if let Some(primary) = prop_metrics {
                data = data.tweak(align_baseline(primary, metrics));
            }
            fonts.font_data.insert("SystemHangul".into(), data.into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                let list = fonts.families.entry(family).or_default();
                list.insert(2.min(list.len()), "SystemHangul".into());
            }
            ctx.data_mut(|d| d.insert_temp(hangul_id(), Hangul::Installed));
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
    fn hangul_is_loaded_only_on_demand_for_both_editor_fonts() {
        let ctx = egui::Context::default();
        request_input_glyphs(&ctx, "Filename 名称 ファイル");
        assert!(!input_fonts_pending(&ctx));
        request_input_glyphs(&ctx, "확장자 추가");
        assert!(input_fonts_pending(&ctx));
        for system in [true, false] {
            install(&ctx, system).unwrap();
            drop(ctx.run(egui::RawInput::default(), |ctx| {
                for font in [
                    egui::FontId::proportional(13.),
                    egui::FontId::monospace(18.),
                ] {
                    assert!(
                        ctx.fonts_mut(|f| f.has_glyphs(&font, "한국어 확장자 추가 보고서 ㅎ 検索"))
                    );
                }
            }));
            request_input_glyphs(&ctx, "한국어");
            assert!(!input_fonts_pending(&ctx));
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

    fn build_synthetic_ttc(faces: &[(&str, u16, i16, i16, usize)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
        out.extend_from_slice(&(faces.len() as u32).to_be_bytes());
        let offsets_pos = out.len();
        out.resize(offsets_pos + faces.len() * 4, 0);

        let mut records_meta = Vec::new();
        for (idx, &(ps, upem, ascent, descent, glyf_len)) in faces.iter().enumerate() {
            let face_off = out.len() as u32;
            out[offsets_pos + idx * 4..offsets_pos + (idx + 1) * 4]
                .copy_from_slice(&face_off.to_be_bytes());
            out.extend_from_slice(&0x0001_0000u32.to_be_bytes());
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&[0u8; 6]);
            let dir_pos = out.len();
            out.resize(dir_pos + 4 * 16, 0);

            let mut head = vec![0u8; 54];
            head[18..20].copy_from_slice(&upem.to_be_bytes());
            let mut hhea = vec![0u8; 36];
            hhea[4..6].copy_from_slice(&ascent.to_be_bytes());
            hhea[6..8].copy_from_slice(&descent.to_be_bytes());

            let utf16: Vec<u8> = ps.encode_utf16().flat_map(u16::to_be_bytes).collect();
            let mut name = Vec::with_capacity(18 + utf16.len());
            name.extend_from_slice(&0u16.to_be_bytes());
            name.extend_from_slice(&1u16.to_be_bytes());
            name.extend_from_slice(&18u16.to_be_bytes());
            name.extend_from_slice(&3u16.to_be_bytes());
            name.extend_from_slice(&1u16.to_be_bytes());
            name.extend_from_slice(&0x0409u16.to_be_bytes());
            name.extend_from_slice(&6u16.to_be_bytes());
            name.extend_from_slice(&(utf16.len() as u16).to_be_bytes());
            name.extend_from_slice(&0u16.to_be_bytes());
            name.extend_from_slice(&utf16);

            let glyf = vec![0x5Au8; glyf_len];
            records_meta.push((
                dir_pos,
                [
                    (*b"head", head),
                    (*b"hhea", hhea),
                    (*b"name", name),
                    (*b"glyf", glyf),
                ],
            ));
        }

        for (dir_pos, tables) in records_meta {
            for (t_idx, (tag, data)) in tables.into_iter().enumerate() {
                while !out.len().is_multiple_of(4) {
                    out.push(0);
                }
                let off = out.len() as u32;
                let len = data.len() as u32;
                out.extend_from_slice(&data);
                let rec = dir_pos + t_idx * 16;
                out[rec..rec + 4].copy_from_slice(&tag);
                out[rec + 8..rec + 12].copy_from_slice(&off.to_be_bytes());
                out[rec + 12..rec + 16].copy_from_slice(&len.to_be_bytes());
            }
        }
        out
    }

    #[test]
    fn ttc_extraction_isolates_single_face_as_borrowed_static_data() {
        let ttc = build_synthetic_ttc(&[
            ("SynthFace-Light", 1000, 860, -140, 4096),
            ("SynthFace-Regular", 1000, 880, -120, 6144),
            ("SynthFace-Bold", 1000, 900, -100, 8192),
        ]);
        let mut tmp = tempfile::Builder::new()
            .suffix(".ttc")
            .tempfile()
            .expect("create synthetic ttc");
        io::Write::write_all(&mut tmp, &ttc).expect("write synthetic ttc");

        let (data, metrics) = load_coretext_face(tmp.path(), "SynthFace-Regular")
            .expect("load synthetic face")
            .expect("target face found");
        assert!(matches!(data.font, std::borrow::Cow::Borrowed(_)));
        assert_eq!(data.index, 0);
        assert!(!data.font.starts_with(b"ttcf"));
        assert!((metrics.upem - 1000.0).abs() < f32::EPSILON);
        assert!((metrics.ascent - 880.0).abs() < f32::EPSILON);
        assert!((metrics.descent + 120.0).abs() < f32::EPSILON);
        assert!(
            data.font.len() * 2 < ttc.len(),
            "extracted={} total={}",
            data.font.len(),
            ttc.len()
        );
        let (parsed_ps, parsed_metrics, rasterizable) =
            parse_face(data.font.as_ref(), 0).expect("valid standalone sfnt");
        assert_eq!(parsed_ps.as_deref(), Some("SynthFace-Regular"));
        assert!(rasterizable);
        assert!((parsed_metrics.ascent - 880.0).abs() < f32::EPSILON);

        // Second lookup reuses the identical cached `'static` slice with zero reallocation.
        let (cached, _) = load_coretext_face(tmp.path(), "SynthFace-Regular")
            .expect("load cached face")
            .expect("cached face found");
        assert!(std::ptr::eq(data.font.as_ref(), cached.font.as_ref()));
    }
}
