//! File icons, SF Symbols and glyphs have separate rasterizers and budgets. Their
//! packed texture pages have the same allocation and lifetime requirements.
use egui::{
    Color32, ColorImage, Context, Id, Rect, TextureHandle, TextureId, TextureOptions, ViewportId,
    pos2,
};
use rustc_hash::FxHashMap;
use std::{
    hash::Hash,
    sync::{Arc, Mutex},
};

const PAD: usize = 1;

pub(super) struct SpriteAtlas<K, V, const SIDE: usize, const KEEP: usize = 0> {
    name: &'static str,
    texture: TextureHandle,
    entries: FxHashMap<K, Option<(Rect, V)>>,
    retired: Vec<TextureHandle>,
    cursor: [usize; 2],
    shelf: usize,
    pass: u64,
    rasters: u8,
    prefix: Vec<Color32>,
    prefix_used: bool,
}

impl<K: Eq + Hash + Send + 'static, V: Copy + Send + 'static, const SIDE: usize, const KEEP: usize>
    SpriteAtlas<K, V, SIDE, KEEP>
{
    fn page(ctx: &Context, name: &'static str, prefix: &[Color32]) -> TextureHandle {
        let mut image = ColorImage::filled([SIDE, SIDE], Color32::TRANSPARENT);
        image.pixels[..prefix.len()].copy_from_slice(prefix);
        ctx.load_texture(name, image, TextureOptions::LINEAR)
    }

    pub fn with<R>(ctx: &Context, name: &'static str, run: impl FnOnce(&mut Self) -> R) -> R {
        let id = Id::new(name);
        let pass = ctx.cumulative_pass_nr_for(ViewportId::ROOT);
        let handle = if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<Self>>>(id)) {
            existing
        } else {
            let created = Arc::new(Mutex::new(Self {
                name,
                texture: Self::page(ctx, name, &[]),
                entries: FxHashMap::default(),
                retired: Vec::new(),
                cursor: [PAD; 2],
                shelf: 0,
                pass,
                rasters: 0,
                prefix: Vec::with_capacity(SIDE * KEEP),
                prefix_used: false,
            }));
            ctx.data_mut(|d| d.get_temp_mut_or(id, created).clone())
        };
        let mut atlas = handle.lock().expect("icon atlas");
        if atlas.pass != pass {
            atlas.pass = pass;
            atlas.rasters = 0;
            atlas.retired.clear();
        }
        run(&mut atlas)
    }

    pub fn texture_id(&self) -> TextureId {
        self.texture.id()
    }

    pub fn held_for_pass(&self, texture: TextureId) -> bool {
        self.retired.iter().any(|page| page.id() == texture)
    }

    pub fn lookup(
        &mut self,
        ctx: &Context,
        key: K,
        budget: Option<u8>,
        rasterize: impl FnOnce() -> Option<(ColorImage, V)>,
    ) -> Option<(TextureId, Rect, V)> {
        if let Some(&value) = self.entries.get(&key) {
            if KEEP != 0 && !self.prefix_used {
                self.prefix_used = value.is_some_and(|(uv, _)| Self::in_prefix(uv));
            }
            return value.map(|(uv, metrics)| (self.texture.id(), uv, metrics));
        }
        if budget.is_some_and(|limit| self.rasters >= limit) {
            ctx.request_repaint();
            return None;
        }
        self.rasters = self.rasters.saturating_add(1);
        let value =
            rasterize().and_then(|(image, metrics)| self.pack(ctx, image).map(|uv| (uv, metrics)));
        self.entries.insert(key, value);
        value.map(|(uv, metrics)| (self.texture.id(), uv, metrics))
    }

    fn in_prefix(uv: Rect) -> bool {
        uv.bottom() <= KEEP as f32 / SIDE as f32
    }

    fn pack(&mut self, ctx: &Context, image: ColorImage) -> Option<Rect> {
        let [w, h] = image.size;
        if w + 2 * PAD > SIDE || h + 2 * PAD > SIDE {
            return None;
        }
        if self.cursor[0] + w + PAD > SIDE {
            self.cursor[0] = PAD;
            self.cursor[1] += self.shelf + PAD;
            self.shelf = 0;
        }
        if self.cursor[1] + h + PAD > SIDE {
            // A pinned handle keeps the allocation alive. Rotate the
            // texture ID and let this pass finish taking its own snapshots.
            // Seed the new page with the frequently reused first shelves.
            // The texture upload is already required. Avoid hundreds of tiny
            // uploads and re-rasterizations in the same frame as the rollover.
            if self.prefix_used && KEEP + h + 2 * PAD <= SIDE {
                self.entries
                    .retain(|_, v| v.is_some_and(|(uv, _)| Self::in_prefix(uv)));
            } else {
                self.prefix.clear();
                self.entries.clear();
            }
            self.prefix_used = false;
            let fresh = Self::page(ctx, self.name, &self.prefix);
            self.retired
                .push(std::mem::replace(&mut self.texture, fresh));
            self.cursor = [PAD, self.prefix.len() / SIDE + PAD];
            self.shelf = 0;
        }
        let [x, y] = self.cursor;
        if y + h <= KEEP {
            let len = SIDE * (y + h);
            if len > self.prefix.len() {
                self.prefix.resize(len, Color32::TRANSPARENT);
            }
            for (row, src) in image.pixels.chunks_exact(w).enumerate() {
                let start = (row + y) * SIDE + x;
                self.prefix[start..start + w].copy_from_slice(src);
            }
        }
        self.texture
            .set_partial([x, y], image, TextureOptions::LINEAR);
        self.cursor[0] += w + PAD;
        self.shelf = self.shelf.max(h);
        let side = SIDE as f32;
        Some(Rect::from_min_max(
            pos2(x as f32 / side, y as f32 / side),
            pos2((x + w) as f32 / side, (y + h) as f32 / side),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layers::pin_shape_textures;
    use egui::{Mesh, Shape, epaint::ClippedShape};

    type Tiny = SpriteAtlas<u8, (), 10>;

    fn pixels(color: Color32) -> (ColorImage, ()) {
        (ColorImage::filled([8, 8], color), ())
    }

    #[test]
    fn rotating_pages_preserves_the_old_texture_for_visible_transitions_only() {
        let ctx = Context::default();
        let mut saved = None;
        let mut last = None;
        let pass = ctx.run(egui::RawInput::default(), |ctx| {
            Tiny::with(ctx, "tiny", |atlas| {
                let (old, uv, ()) = atlas
                    .lookup(ctx, 1, None, || Some(pixels(Color32::RED)))
                    .unwrap();
                let (new, _, ()) = atlas
                    .lookup(ctx, 2, None, || Some(pixels(Color32::BLUE)))
                    .unwrap();
                assert_ne!(old, new);
                assert_eq!(atlas.retired.len(), 1);
                let mut m = Mesh::with_texture(old);
                m.add_rect_with_uv(
                    Rect::from_min_max(pos2(0., 0.), pos2(8., 8.)),
                    uv,
                    Color32::WHITE,
                );
                let shape = ClippedShape {
                    clip_rect: Rect::EVERYTHING,
                    shape: Shape::mesh(m),
                };
                let pins = pin_shape_textures(ctx, &[shape]);
                assert_eq!(pins.len(), 1);
                saved = Some((old, pins));
                last = Some(new);
            });
        });
        let (old, pins) = saved.unwrap();
        let latest = last.unwrap();
        assert_eq!(
            pass.textures_delta
                .set
                .iter()
                .filter(|(id, _)| *id == old)
                .count(),
            2
        );
        drop(ctx.run(egui::RawInput::default(), |ctx| {
            Tiny::with(ctx, "tiny", |atlas| {
                assert_eq!(atlas.retired.len(), 0);
                assert_eq!(
                    atlas.lookup(ctx, 2, None, || unreachable!()).unwrap().0,
                    latest
                );
            });
        }));
        let textures = ctx.tex_manager();
        assert!(textures.read().meta(old).is_some());
        drop(pins);
        assert!(textures.read().meta(old).is_none());
        assert!(textures.read().meta(latest).is_some());
    }

    #[test]
    fn active_prefix_survives_one_rollover_without_uploading_glyphs_again() {
        type Sheet = SpriteAtlas<u8, (), 16, 4>;
        let ctx = Context::default();
        let mut target = None;
        let pass = ctx.run(egui::RawInput::default(), |ctx| {
            Sheet::with(ctx, "prefix", |sheet| {
                let block = |height, color| Some((ColorImage::filled([14, height], color), ()));
                let (old, uv, ()) = sheet
                    .lookup(ctx, 1, None, || block(3, Color32::RED))
                    .unwrap();
                assert_eq!(
                    sheet.lookup(ctx, 1, None, || unreachable!()).unwrap().0,
                    old
                );
                sheet
                    .lookup(ctx, 2, None, || block(10, Color32::BLUE))
                    .unwrap();
                let (next, lower, ()) = sheet
                    .lookup(ctx, 3, None, || block(10, Color32::GREEN))
                    .unwrap();
                assert_ne!(next, old);
                assert!(!sheet.entries.contains_key(&2));
                assert!(lower.top() > uv.bottom());
                assert_eq!(
                    sheet.lookup(ctx, 1, None, || unreachable!()),
                    Some((next, uv, ()))
                );
                assert_eq!(sheet.prefix.len(), 16 * 4);
                target = Some(next);
                // Oversized glyphs must reclaim the whole page, including the prefix.
                let (full, _, ()) = sheet
                    .lookup(ctx, 4, None, || block(14, Color32::BLUE))
                    .unwrap();
                assert_ne!(full, next);
                assert!(!sheet.entries.contains_key(&1));
            });
        });
        let uploads = pass
            .textures_delta
            .set
            .iter()
            .filter(|(id, _)| Some(*id) == target)
            .map(|(_, change)| change)
            .collect::<Vec<_>>();
        assert_eq!(uploads.len(), 2);
        let egui::ImageData::Color(page) = &uploads[0].image;
        assert_eq!(page[(1, 1)], Color32::RED);
        assert_eq!(page[(14, 3)], Color32::RED);
        assert_eq!(page[(4, 4)], Color32::TRANSPARENT);
        assert_eq!(uploads[1].pos, Some([1, 5]));
    }

    #[test]
    fn raster_budget_is_shared_per_pass_and_does_not_cache_deferred_misses() {
        let ctx = Context::default();
        drop(ctx.run(egui::RawInput::default(), |ctx| {
            Tiny::with(ctx, "budget", |atlas| {
                assert!(
                    atlas
                        .lookup(ctx, 1, Some(1), || Some(pixels(Color32::RED)))
                        .is_some()
                );
                assert!(atlas.lookup(ctx, 1, Some(1), || unreachable!()).is_some());
                assert!(atlas.lookup(ctx, 2, Some(1), || unreachable!()).is_none());
                assert!(
                    atlas
                        .lookup(ctx, 3, None, || Some(pixels(Color32::BLUE)))
                        .is_some()
                );
            });
        }));
        drop(ctx.run(egui::RawInput::default(), |ctx| {
            Tiny::with(ctx, "budget", |atlas| {
                assert!(
                    atlas
                        .lookup(ctx, 2, Some(1), || Some(pixels(Color32::GREEN)))
                        .is_some()
                );
            });
        }));
    }
}
