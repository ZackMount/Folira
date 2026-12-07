use super::{EPOCH_ID, MIN_LIVE_EPOCH_ID};
use crate::{
    macos::text::{self as native, AlignX, FontStyle},
    tokens::palette,
};
use egui::{Color32, ColorImage, Context, Id, Rect, TextureHandle, TextureOptions, pos2, vec2};
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex};

const ATLAS_WIDTH: usize = 2048;
const ATLAS_HEIGHT: usize = 1024;
const INITIAL_ATLAS_HEIGHT: usize = 256;
const MAX_ATLAS_PAGES: usize = 4;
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

#[derive(Clone, Copy, Debug)]
pub(super) struct Entry {
    pub(super) page: usize,
    pub(super) uv: Rect,
    pub(super) width_pt: f32,
    pub(super) height_pt: f32,
    pub(super) content_width_pt: f32,
    pub(super) baseline_from_top_pt: f32,
    pub(super) optical_mid_from_top_pt: f32,
    pub(super) pad_pt: f32,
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
    fn new(ctx: &Context, serial: u64, page_idx: usize, height: usize) -> Self {
        let texture = ctx.load_texture(
            format!("folira-coretext-atlas-{serial}-{page_idx}"),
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

impl Atlas {
    fn new(ctx: &Context, dark: bool, scale: f32) -> Self {
        let page = AtlasPage::new(ctx, 0, 0, INITIAL_ATLAS_HEIGHT);
        ctx.data_mut(|d| {
            d.insert_temp(Id::new(EPOCH_ID), 0_u64);
            d.insert_temp(Id::new(MIN_LIVE_EPOCH_ID), 0_u64);
        });
        Self {
            pages: vec![page],
            retired: Vec::new(),
            retired_until_pass: 0,
            dark,
            scale_bits: scale.to_bits(),
            epoch: 0,
            last_pass: ctx.cumulative_pass_nr(),
            entries: FxHashMap::default(),
        }
    }

    fn reset(&mut self, ctx: &Context, dark: bool, scale: f32, keep_retired: bool, pass: u64) {
        self.dark = dark;
        self.scale_bits = scale.to_bits();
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
        self.pages
            .push(AtlasPage::new(ctx, self.epoch, 0, INITIAL_ATLAS_HEIGHT));
        let min_live = if keep_retired { prev_epoch } else { self.epoch };
        ctx.data_mut(|d| {
            d.insert_temp(Id::new(EPOCH_ID), self.epoch);
            d.insert_temp(Id::new(MIN_LIVE_EPOCH_ID), min_live);
        });
    }

    fn begin_pass(&mut self, ctx: &Context, dark: bool, scale: f32) {
        let pass = ctx.cumulative_pass_nr();
        let mode_changed = self.dark != dark || self.scale_bits != scale.to_bits();
        let new_pass = pass != self.last_pass;
        self.last_pass = pass;
        if new_pass && !self.retired.is_empty() && pass >= self.retired_until_pass {
            self.retired.clear();
            ctx.data_mut(|d| d.insert_temp(Id::new(MIN_LIVE_EPOCH_ID), self.epoch));
        }
        // Never wipe an atlas page mid-pass (which would erase text already emitted earlier
        // in the same frame). Evict excess pages only at the clean boundary of a new pass,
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
        self.pages
            .push(AtlasPage::new(ctx, self.epoch, next_idx, ATLAS_HEIGHT));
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
        if let Some(&entry) = self.entries.get(&key) {
            return Some((entry, self.pages[entry.page].texture.id()));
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
                    max_width: f32::from_bits(w),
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
                color_bitmap: false,
            };
            self.entries.insert(key, entry);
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
            color_bitmap,
        };
        let tex_id = self.pages[page].texture.id();
        self.entries.insert(key, entry);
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

pub(crate) fn release_retired(ctx: &Context) {
    let id = Id::new("folira-coretext-atlas-state");
    if let Some(shared) = ctx.data(|data| data.get_temp::<Arc<Mutex<Atlas>>>(id)) {
        let mut atlas = shared.lock().expect("text atlas mutex");
        if !atlas.retired.is_empty() {
            atlas.retired.clear();
            ctx.data_mut(|data| data.insert_temp(Id::new(MIN_LIVE_EPOCH_ID), atlas.epoch));
        }
    }
}

pub(super) fn with_atlas<R>(ctx: &Context, f: impl FnOnce(&mut Atlas, f32) -> R) -> R {
    let dark = palette(ctx).dark;
    let scale = ctx.pixels_per_point().max(1.0);
    let id = Id::new("folira-coretext-atlas-state");
    let shared = if let Some(s) = ctx.data(|d| d.get_temp::<Arc<Mutex<Atlas>>>(id)) {
        s
    } else {
        let created = Arc::new(Mutex::new(Atlas::new(ctx, dark, scale)));
        ctx.data_mut(|d| d.insert_temp(id, created.clone()));
        created
    };
    let mut guard = shared.lock().expect("text atlas mutex");
    guard.begin_pass(ctx, dark, scale);
    f(&mut guard, scale)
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
}
