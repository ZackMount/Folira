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

pub(super) struct SpriteAtlas<K, V, const SIDE: usize> {
    name: &'static str,
    texture: TextureHandle,
    entries: FxHashMap<K, Option<(Rect, V)>>,
    retired: Vec<TextureHandle>,
    cursor: [usize; 2],
    shelf: usize,
    pass: u64,
    rasters: u8,
}

impl<K: Eq + Hash + Send + 'static, V: Copy + Send + 'static, const SIDE: usize>
    SpriteAtlas<K, V, SIDE>
{
    fn blank(ctx: &Context, name: &'static str) -> TextureHandle {
        ctx.load_texture(
            name,
            ColorImage::filled([SIDE, SIDE], Color32::TRANSPARENT),
            TextureOptions::LINEAR,
        )
    }

    pub fn with<R>(ctx: &Context, name: &'static str, run: impl FnOnce(&mut Self) -> R) -> R {
        let id = Id::new(name);
        let pass = ctx.cumulative_pass_nr_for(ViewportId::ROOT);
        let handle = if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<Self>>>(id)) {
            existing
        } else {
            let created = Arc::new(Mutex::new(Self {
                name,
                texture: Self::blank(ctx, name),
                entries: FxHashMap::default(),
                retired: Vec::new(),
                cursor: [PAD; 2],
                shelf: 0,
                pass,
                rasters: 0,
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

    pub fn lookup(
        &mut self,
        ctx: &Context,
        key: K,
        budget: Option<u8>,
        rasterize: impl FnOnce() -> Option<(ColorImage, V)>,
    ) -> Option<(TextureId, Rect, V)> {
        if let Some(&value) = self.entries.get(&key) {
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
            let fresh = Self::blank(ctx, self.name);
            self.retired
                .push(std::mem::replace(&mut self.texture, fresh));
            self.entries.clear();
            self.cursor = [PAD; 2];
            self.shelf = 0;
        }
        let [x, y] = self.cursor;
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
