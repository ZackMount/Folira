use super::{epoch_id, min_live_epoch_id};
use crate::{
    macos::text::{self as native, AlignX, FontStyle},
    tokens::palette,
};
use egui::{Color32, ColorImage, Context, Id, Rect, TextureHandle, TextureOptions, pos2, vec2};
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex};

const ATLAS_WIDTH: usize = 2048;
const ATLAS_HEIGHT: usize = 1024;
const INITIAL_ATLAS_HEIGHT: usize = 512;
const MAX_ATLAS_PAGES: usize = 6;
const MAX_SCALES: usize = 2;
const RETIRED_GRACE_PASSES: u64 = 4;
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum WrapMode {
    Line,
    Truncate(u32),
    Wrap(u32, AlignX),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Key {
    pub(super) text: String,
    pub(super) style: FontStyle,
    pub(super) size_tenths: u16,
    pub(super) system: bool,
    pub(super) mode: WrapMode,
    pub(super) color_rgb: Option<[u8; 3]>,
}

#[derive(Clone, Debug)]
pub(super) struct Entry {
    pub(super) page: usize,
    pub(super) uv: Rect,
    pub(super) width_pt: f32,
    pub(super) height_pt: f32,
    pub(super) content_width_pt: f32,
    pub(super) baseline_from_top_pt: f32,
    pub(super) optical_mid_from_top_pt: f32,
    pub(super) pad_pt: f32,
    pub(super) lines: u16,
    pub(super) line_widths: Arc<[f32]>,
    pub(super) color_bitmap: bool,
}

struct AtlasPage {
    texture: TextureHandle,
    cursor_x: usize,
    cursor_y: usize,
    row_height: usize,
    height: usize,
}

impl AtlasPage {
    fn new(ctx: &Context, scale_bits: u32, serial: u64, page_idx: usize, height: usize) -> Self {
        let texture = ctx.load_texture(
            format!("folira-coretext-atlas-{scale_bits:x}-{serial}-{page_idx}"),
            ColorImage::filled([ATLAS_WIDTH, height], Color32::TRANSPARENT),
            TextureOptions::LINEAR,
        );
        Self {
            texture,
            cursor_x: 0,
            cursor_y: 0,
            row_height: 0,
            height,
        }
    }

    fn alloc(&mut self, width: usize, height: usize) -> Option<(usize, usize)> {
        if width > ATLAS_WIDTH || height > self.height {
            return None;
        }
        if self.cursor_x + width > ATLAS_WIDTH {
            self.cursor_x = 0;
            self.cursor_y += self.row_height;
            self.row_height = 0;
        }
        if self.cursor_y + height > self.height {
            return None;
        }
        let pos = (self.cursor_x, self.cursor_y);
        self.cursor_x += width;
        self.row_height = self.row_height.max(height);
        Some(pos)
    }
}

pub(super) struct Atlas {
    pages: Vec<AtlasPage>,
    retired: Vec<AtlasPage>,
    retired_until_pass: u64,
    dark: bool,
    scale_bits: u32,
    epoch: u64,
    last_pass: u64,
    entries: FxHashMap<Key, Entry>,
}

fn root_pass(ctx: &Context) -> u64 {
    ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT)
}

impl Atlas {
    fn new(ctx: &Context, dark: bool, scale: f32) -> Self {
        let scale_bits = scale.to_bits();
        let page = AtlasPage::new(ctx, scale_bits, 0, 0, INITIAL_ATLAS_HEIGHT);
        ctx.data_mut(|d| {
            d.insert_temp(epoch_id(scale_bits), 0_u64);
            d.insert_temp(min_live_epoch_id(scale_bits), 0_u64);
        });
        Self {
            pages: vec![page],
            retired: Vec::new(),
            retired_until_pass: 0,
            dark,
            scale_bits,
            epoch: 0,
            last_pass: root_pass(ctx),
            entries: FxHashMap::default(),
        }
    }

    fn reset(&mut self, ctx: &Context, dark: bool, scale: f32, keep_retired: bool, pass: u64) {
        let new_scale_bits = scale.to_bits();
        if self.scale_bits != new_scale_bits {
            let old_scale = self.scale_bits;
            let evicted = self.epoch.wrapping_add(1);
            ctx.data_mut(|d| {
                d.insert_temp(epoch_id(old_scale), evicted);
                d.insert_temp(min_live_epoch_id(old_scale), evicted);
            });
        }
        self.dark = dark;
        self.scale_bits = new_scale_bits;
        let prev_epoch = self.epoch;
        self.epoch = self.epoch.wrapping_add(1);
        self.entries.clear();
        if keep_retired {
            self.retired = std::mem::take(&mut self.pages);
            self.retired_until_pass = pass.saturating_add(RETIRED_GRACE_PASSES);
        } else {
            self.retired.clear();
            self.retired_until_pass = 0;
            self.pages.clear();
        }
        self.pages.push(AtlasPage::new(
            ctx,
            self.scale_bits,
            self.epoch,
            0,
            INITIAL_ATLAS_HEIGHT,
        ));
        let min_live = if keep_retired { prev_epoch } else { self.epoch };
        ctx.data_mut(|d| {
            d.insert_temp(epoch_id(self.scale_bits), self.epoch);
            d.insert_temp(min_live_epoch_id(self.scale_bits), min_live);
        });
    }

    fn begin_pass(&mut self, ctx: &Context, dark: bool, scale: f32) {
        let pass = root_pass(ctx);
        let mode_changed = self.dark != dark || self.scale_bits != scale.to_bits();
        let new_pass = pass != self.last_pass;
        self.last_pass = pass;
        if new_pass && !self.retired.is_empty() && pass >= self.retired_until_pass {
            self.retired.clear();
            ctx.data_mut(|d| d.insert_temp(min_live_epoch_id(self.scale_bits), self.epoch));
        }
        // Never wipe an atlas page mid-pass (which would erase text already emitted earlier
        // in the same frame). Evict excess pages only at the clean boundary of a new root pass,
        // keeping the previous epoch's textures alive for a short grace window so retained
        // snapshots never drop out during lock contention.
        if mode_changed {
            self.reset(ctx, dark, scale, false, pass);
        } else if new_pass && self.pages.len() > MAX_ATLAS_PAGES {
            self.reset(ctx, dark, scale, true, pass);
        }
    }

    fn alloc(
        &mut self,
        ctx: &Context,
        width: usize,
        height: usize,
    ) -> Option<(usize, usize, usize)> {
        if width > ATLAS_WIDTH || height > ATLAS_HEIGHT {
            return None;
        }
        let last_idx = self.pages.len() - 1;
        if let Some((ax, ay)) = self.pages[last_idx].alloc(width, height) {
            return Some((last_idx, ax, ay));
        }
        let next_idx = self.pages.len();
        self.pages.push(AtlasPage::new(
            ctx,
            self.scale_bits,
            self.epoch,
            next_idx,
            ATLAS_HEIGHT,
        ));
        let (ax, ay) = self.pages[next_idx].alloc(width, height)?;
        Some((next_idx, ax, ay))
    }

    pub(super) fn get_or_insert(
        &mut self,
        ctx: &Context,
        key: Key,
        size: f32,
        scale: f32,
    ) -> Option<(Entry, egui::TextureId)> {
        if let Some(entry) = self.entries.get(&key) {
            return Some((entry.clone(), self.pages[entry.page].texture.id()));
        }
        let raster = match key.mode {
            WrapMode::Line => native::rasterize_line(
                &key.text,
                key.style,
                size,
                key.system,
                None,
                key.color_rgb,
                scale,
            ),
            WrapMode::Truncate(w) => native::rasterize_line(
                &key.text,
                key.style,
                size,
                key.system,
                Some(f32::from_bits(w)),
                key.color_rgb,
                scale,
            ),
            WrapMode::Wrap(w, align) => native::rasterize_wrap(
                &key.text,
                native::WrapSpec {
                    style: key.style,
                    size,
                    system: key.system,
                    max_width: if w == u32::MAX {
                        16384.0
                    } else {
                        f32::from_bits(w)
                    },
                    align,
                    color_rgb: key.color_rgb,
                    scale,
                },
            ),
        };
        if raster.width_px == 0 || raster.height_px == 0 {
            let entry = Entry {
                page: 0,
                uv: Rect::ZERO,
                width_pt: 0.0,
                height_pt: raster.height_pt,
                content_width_pt: 0.0,
                baseline_from_top_pt: raster.baseline_from_top_pt,
                optical_mid_from_top_pt: raster.optical_mid_from_top_pt,
                pad_pt: 0.0,
                lines: 0,
                line_widths: Arc::from([]),
                color_bitmap: false,
            };
            self.entries.insert(key, entry.clone());
            return Some((entry, self.pages[0].texture.id()));
        }

        let alloc_w = raster.width_px + 2;
        let alloc_h = raster.height_px + 2;
        let (page, ax, ay) = self.alloc(ctx, alloc_w, alloc_h)?;

        let (pixels, color_bitmap) = pack_atlas_pixels(&raster, alloc_w, alloc_h, self.dark);
        self.pages[page].texture.set_partial(
            [ax, ay],
            ColorImage {
                size: [alloc_w, alloc_h],
                source_size: vec2(alloc_w as f32, alloc_h as f32),
                pixels,
            },
            TextureOptions::LINEAR,
        );

        let inv_w = 1.0 / ATLAS_WIDTH as f32;
        let inv_h = 1.0 / self.pages[page].height as f32;
        let uv = Rect::from_min_max(
            pos2((ax + 1) as f32 * inv_w, (ay + 1) as f32 * inv_h),
            pos2(
                (ax + 1 + raster.width_px) as f32 * inv_w,
                (ay + 1 + raster.height_px) as f32 * inv_h,
            ),
        );
        let entry = Entry {
            page,
            uv,
            width_pt: raster.width_pt,
            height_pt: raster.height_pt,
            content_width_pt: raster.content_width_pt,
            baseline_from_top_pt: raster.baseline_from_top_pt,
            optical_mid_from_top_pt: raster.optical_mid_from_top_pt,
            pad_pt: raster.pad_pt,
            lines: raster.lines.min(u16::MAX as usize) as u16,
            line_widths: raster.line_widths.into(),
            color_bitmap,
        };
        let tex_id = self.pages[page].texture.id();
        self.entries.insert(key, entry.clone());
        Some((entry, tex_id))
    }
}

fn pack_atlas_pixels(
    raster: &native::Rasterized,
    alloc_w: usize,
    alloc_h: usize,
    dark: bool,
) -> (Vec<Color32>, bool) {
    let mut pixels = vec![Color32::TRANSPARENT; alloc_w * alloc_h];
    let color_bitmap = match &raster.pixels {
        native::Pixels::Gray(coverage) => {
            for y in 0..raster.height_px {
                let src = &coverage[y * raster.width_px..(y + 1) * raster.width_px];
                let dst =
                    &mut pixels[(y + 1) * alloc_w + 1..(y + 1) * alloc_w + 1 + raster.width_px];
                for (&cov, out) in src.iter().zip(dst.iter_mut()) {
                    if cov > 0 {
                        let alpha = if dark {
                            let c = f32::from(cov) / 255.0;
                            ((2.0 * c - c * c).clamp(0.0, 1.0) * 255.0).round() as u8
                        } else {
                            cov
                        };
                        *out = Color32::from_white_alpha(alpha);
                    }
                }
            }
            false
        }
        native::Pixels::Rgba(rgba) => {
            for y in 0..raster.height_px {
                let src = &rgba[y * raster.width_px * 4..(y + 1) * raster.width_px * 4];
                let dst =
                    &mut pixels[(y + 1) * alloc_w + 1..(y + 1) * alloc_w + 1 + raster.width_px];
                for (px, out) in src.as_chunks::<4>().0.iter().zip(dst.iter_mut()) {
                    if px[3] > 0 {
                        *out = Color32::from_rgba_premultiplied(px[0], px[1], px[2], px[3]);
                    }
                }
            }
            true
        }
    };
    (pixels, color_bitmap)
}

fn collect_mesh_textures(shape: &egui::Shape, out: &mut Vec<egui::TextureId>) {
    match shape {
        egui::Shape::Mesh(mesh) => {
            if mesh.texture_id != egui::TextureId::default() && !out.contains(&mesh.texture_id) {
                out.push(mesh.texture_id);
            }
        }
        egui::Shape::Vec(children) => {
            for child in children {
                collect_mesh_textures(child, out);
            }
        }
        _ => {}
    }
}

/// Retain separate per-DPI atlases (up to `MAX_SCALES`) so windows on mixed-DPI displays
/// (e.g. Retina 2x main window + 1x external monitor Preferences) never ping-pong wipe the atlas.
struct AtlasBank {
    atlases: Vec<Atlas>,
}

impl AtlasBank {
    fn new(ctx: &Context, dark: bool, scale: f32) -> Self {
        Self {
            atlases: vec![Atlas::new(ctx, dark, scale)],
        }
    }

    fn select(&mut self, ctx: &Context, dark: bool, scale: f32) -> &mut Atlas {
        let scale_bits = scale.to_bits();
        if let Some(pos) = self.atlases.iter().position(|a| a.scale_bits == scale_bits) {
            let atlas = &mut self.atlases[pos];
            atlas.begin_pass(ctx, dark, scale);
            return atlas;
        }
        if self.atlases.len() < MAX_SCALES {
            self.atlases.push(Atlas::new(ctx, dark, scale));
            return self.atlases.last_mut().expect("pushed atlas");
        }
        let target = &mut self.atlases[0];
        target.begin_pass(ctx, dark, scale);
        target
    }
}

/// Retain `TextureHandle` clones for every CoreText atlas texture referenced by `shapes` so
/// frozen snapshots (tile ghosts) never reference a freed GPU texture even if the text atlas
/// rotates while the snapshot is still fading out.
pub(crate) fn snapshot_textures(
    ctx: &Context,
    shapes: &[egui::epaint::ClippedShape],
) -> Arc<[TextureHandle]> {
    let id = Id::new("folira-coretext-atlas-state");
    let Some(shared) = ctx.data(|data| data.get_temp::<Arc<Mutex<AtlasBank>>>(id)) else {
        return Arc::from([]);
    };
    let mut used = Vec::new();
    for item in shapes {
        collect_mesh_textures(&item.shape, &mut used);
    }
    if used.is_empty() {
        return Arc::from([]);
    }
    let bank = shared.lock().expect("text atlas mutex");
    let mut kept: Vec<TextureHandle> = Vec::new();
    for atlas in &bank.atlases {
        for handle in atlas
            .pages
            .iter()
            .chain(atlas.retired.iter())
            .map(|p| &p.texture)
        {
            let tid = handle.id();
            if used.contains(&tid) && !kept.iter().any(|h| h.id() == tid) {
                kept.push(handle.clone());
            }
        }
    }
    Arc::from(kept)
}

pub(crate) fn release_retired(ctx: &Context) {
    let id = Id::new("folira-coretext-atlas-state");
    if let Some(shared) = ctx.data(|data| data.get_temp::<Arc<Mutex<AtlasBank>>>(id)) {
        let mut bank = shared.lock().expect("text atlas mutex");
        let mut updated = Vec::new();
        for atlas in &mut bank.atlases {
            if !atlas.retired.is_empty() {
                atlas.retired.clear();
                updated.push((atlas.scale_bits, atlas.epoch));
            }
        }
        if !updated.is_empty() {
            ctx.data_mut(|data| {
                for (scale_bits, epoch) in updated {
                    data.insert_temp(min_live_epoch_id(scale_bits), epoch);
                }
            });
        }
    }
}

pub(super) fn with_atlas<R>(ctx: &Context, f: impl FnOnce(&mut Atlas, f32) -> R) -> R {
    let dark = palette(ctx).dark;
    let scale = ctx.pixels_per_point().max(1.0);
    let id = Id::new("folira-coretext-atlas-state");
    let shared = if let Some(s) = ctx.data(|d| d.get_temp::<Arc<Mutex<AtlasBank>>>(id)) {
        s
    } else {
        let created = Arc::new(Mutex::new(AtlasBank::new(ctx, dark, scale)));
        ctx.data_mut(|d| d.insert_temp(id, created.clone()));
        created
    };
    let mut guard = shared.lock().expect("text atlas mutex");
    let atlas = guard.select(ctx, dark, scale);
    f(atlas, scale)
}

#[cfg(test)]
mod tests {
    use super::native;

    #[test]
    fn apple_color_emoji_renders_true_rgba_channels_and_excludes_korean() {
        assert!(native::may_contain_color_emoji("😳.png"));
        assert!(native::may_contain_color_emoji("🙏.png"));
        assert!(native::may_contain_color_emoji("🚬.png"));
        assert!(!native::may_contain_color_emoji("普通中文.rs"));
        assert!(!native::may_contain_color_emoji("한국어"));
        assert!(!native::may_contain_color_emoji("日本語"));
        assert!(!native::may_contain_color_emoji("繁體中文"));
        assert!(!native::may_contain_color_emoji("⌥Space"));

        // Yellow face emoji 😳 must produce warm yellow pixels (R > G > B), never ABGR-swapped magenta.
        let face = native::rasterize_line(
            "😳.png",
            native::FontStyle::Regular,
            14.0,
            true,
            None,
            Some([205, 214, 244]),
            2.0,
        );
        let native::Pixels::Rgba(face_rgba) = face.pixels else {
            panic!("expected RGBA bitmap for 😳.png");
        };
        let yellow_px = face_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 160 && px[0] > 180 && px[1] > 120 && px[2] < 100)
            .count();
        let magenta_px = face_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 160 && px[0] > 180 && px[2] > 140 && px[1] < 100)
            .count();
        assert!(
            yellow_px > 40 && yellow_px > magenta_px * 3,
            "expected warm yellow face pixels, got yellow={yellow_px}, magenta={magenta_px}"
        );

        // Praying hands emoji 🙏 must produce true blue sleeve pixels (B > R + 40), never pink.
        let pray = native::rasterize_line(
            "🙏.png",
            native::FontStyle::Regular,
            14.0,
            true,
            None,
            Some([205, 214, 244]),
            2.0,
        );
        let native::Pixels::Rgba(pray_rgba) = pray.pixels else {
            panic!("expected RGBA bitmap for 🙏.png");
        };
        let blue_px = pray_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 140 && px[2] > 150 && px[2] > px[0].saturating_add(40))
            .count();
        assert!(blue_px > 10, "expected blue sleeve pixels, got {blue_px}");
    }

    #[test]
    fn multipage_atlas_never_wipes_mid_pass_and_keeps_grace_epoch() {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(2.0);
        let mut atlas = None;
        let mut initial_epoch = 0;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            let mut a = super::Atlas::new(ctx, true, 2.0);
            initial_epoch = crate::text::atlas_epoch(ctx);
            // Allocate enough tall slabs in a single pass to exceed MAX_ATLAS_PAGES + 1 pages.
            let mut pages_seen = std::collections::HashSet::new();
            for _ in 0..((super::MAX_ATLAS_PAGES + 1) * 4) {
                let (page, _, _) = a.alloc(ctx, 1800, 600).expect("page alloc");
                pages_seen.insert(page);
            }
            assert!(pages_seen.len() > super::MAX_ATLAS_PAGES);
            assert_eq!(crate::text::atlas_epoch(ctx), initial_epoch);
            atlas = Some(a);
        });
        let mut atlas = atlas.expect("initialized in pass 0");

        // Next pass rotates cleanly while keeping the previous epoch resident for grace frames.
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            atlas.begin_pass(ctx, true, 2.0);
        });
        let rotated = crate::text::atlas_epoch(&ctx);
        assert_eq!(rotated, initial_epoch + 1);
        assert_eq!(atlas.pages.len(), 1);
        assert!(crate::text::atlas_epoch_live(&ctx, initial_epoch));
        assert!(crate::text::atlas_epoch_live(&ctx, rotated));

        // After the grace passes elapse, retired textures are freed cleanly.
        for _ in 0..=super::RETIRED_GRACE_PASSES {
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                atlas.begin_pass(ctx, true, 2.0);
            });
        }
        assert!(atlas.retired.is_empty());
        assert!(!crate::text::atlas_epoch_live(&ctx, initial_epoch));
        assert!(crate::text::atlas_epoch_live(&ctx, rotated));
    }

    #[test]
    fn paint_truncated_and_wrapped_reuse_entry_when_text_fits() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for step in 0..50 {
                    let w = 240.0 + step as f32 * 12.0;
                    let r = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(w, 24.0));
                    crate::text::paint_truncated(
                        ui.painter(),
                        r,
                        egui::Align::Min,
                        "磁盘树",
                        crate::tokens::TextRole::Body,
                        false,
                        egui::Color32::BLACK,
                    );
                    crate::text::paint_wrapped(
                        ui.painter(),
                        r,
                        egui::Align::Min,
                        "逻辑大小",
                        crate::tokens::TextRole::Body,
                        false,
                        egui::Color32::BLACK,
                    );
                }
            });
        });
        let count = super::with_atlas(&ctx, |atlas, _| atlas.entries.len());
        assert_eq!(
            count, 2,
            "widths wider than text must reuse cached entries instead of thrashing atlas"
        );
    }

    #[test]
    fn narrow_truncate_width_never_spills_untruncated_text() {
        let long_name = "rebuild-21ee83ab-20261110033848-very-long-directory-name";
        let full = native::rasterize_line(
            long_name,
            native::FontStyle::Regular,
            13.0,
            true,
            None,
            None,
            2.0,
        );
        assert!(full.content_width_pt > 200.0);

        // Widths narrower than the ellipsis token must never fall back to the full untruncated line.
        for limit in [0.0_f32, 1.0, 3.0, 6.0, 8.0, 12.0, 24.0, 60.0] {
            let r = native::rasterize_line(
                long_name,
                native::FontStyle::Regular,
                13.0,
                true,
                Some(limit),
                None,
                2.0,
            );
            assert!(
                r.truncated,
                "expected truncated=true for limit={limit}, got false"
            );
            assert!(
                r.content_width_pt <= limit + 1.0,
                "truncated line spilled past limit={limit}: content_width_pt={}",
                r.content_width_pt
            );
        }

        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for w in [-4.0_f32, 0.0, 1.0, 4.0, 8.0] {
                    let rect =
                        egui::Rect::from_min_size(egui::pos2(20.0, 20.0), egui::vec2(w, 24.0));
                    crate::text::paint_truncated(
                        ui.painter(),
                        rect,
                        egui::Align::Min,
                        long_name,
                        crate::tokens::TextRole::Body,
                        false,
                        egui::Color32::BLACK,
                    );
                }
            });
        });
        for cs in &out.shapes {
            if let egui::Shape::Mesh(m) = &cs.shape {
                for v in &m.vertices {
                    assert!(
                        v.pos.x <= 30.0,
                        "narrow paint_truncated leaked vertex at x={}",
                        v.pos.x
                    );
                }
            }
        }
    }

    #[test]
    fn atlas_bank_preserves_entries_across_mixed_dpi_scales() {
        let ctx = egui::Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));

        let run_at_scale = |scale: f32, label: &str| -> (usize, u64) {
            ctx.set_pixels_per_point(scale);
            let mut input = egui::RawInput::default();
            input
                .viewports
                .get_mut(&egui::ViewportId::ROOT)
                .expect("root viewport")
                .native_pixels_per_point = Some(scale);
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let r =
                        egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 24.0));
                    crate::text::paint_line(
                        ui.painter(),
                        r,
                        egui::Align::Min,
                        label,
                        crate::tokens::TextRole::Body,
                        false,
                        egui::Color32::BLACK,
                    );
                });
            });
            let count = super::with_atlas(&ctx, |atlas, _| atlas.entries.len());
            (count, crate::text::atlas_epoch(&ctx))
        };

        let (c2_before, e2_before) = run_at_scale(2.0, "Retina-2x");
        assert_eq!(c2_before, 1);
        assert_eq!(e2_before, 0);

        let (c1, e1) = run_at_scale(1.0, "External-1x");
        assert_eq!(c1, 1);
        assert_eq!(e1, 0);

        // Returning to 2x must keep the cached 2x atlas intact with zero reset or epoch bump.
        let (c2_after, e2_after) = run_at_scale(2.0, "Retina-2x-second");
        assert_eq!(
            c2_after, 2,
            "2x atlas entries were wiped when a 1x viewport rendered"
        );
        assert_eq!(e2_after, 0);
        assert!(crate::text::atlas_epoch_live(&ctx, e2_before));
    }
}
