use crate::{macos::symbols, tokens::palette};
use egui::{
    Color32, ColorImage, Context, Id, Mesh, Painter, Rect, Shape, TextureHandle, TextureOptions,
    pos2, vec2,
};
use rustc_hash::FxHashMap;
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Search,
    Grid,
    Stack,
    Folder,
    Info,
    Pulse,
    Share,
    Bell,
    Sun,
    Moon,
    Settings,
    Close,
    Expand,
    Restore,
    Refresh,
    Detach,
    Dock,
    Check,
    Globe,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    File,
    HardDrive,
    Copy,
    Trash,
    ExternalLink,
    Pause,
    Play,
    Filter,
    Help,
    Plus,
    Shield,
}

impl Icon {
    pub const ALL: [Self; 33] = [
        Self::Search,
        Self::Grid,
        Self::Stack,
        Self::Folder,
        Self::Info,
        Self::Pulse,
        Self::Share,
        Self::Bell,
        Self::Sun,
        Self::Moon,
        Self::Settings,
        Self::Close,
        Self::Expand,
        Self::Restore,
        Self::Refresh,
        Self::Detach,
        Self::Dock,
        Self::Check,
        Self::Globe,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::ChevronUp,
        Self::File,
        Self::HardDrive,
        Self::Copy,
        Self::Trash,
        Self::ExternalLink,
        Self::Pause,
        Self::Play,
        Self::Filter,
        Self::Help,
        Self::Plus,
        Self::Shield,
    ];

    /// Official macOS SF Symbol name rendered natively via `AppKit` `NSImage`.
    #[must_use]
    pub const fn sf_symbol(self) -> &'static str {
        match self {
            Self::Search => "magnifyingglass",
            Self::Grid => "square.grid.2x2",
            Self::Stack => "list.bullet.rectangle",
            Self::Folder => "folder",
            Self::Info => "info.circle",
            Self::Pulse => "waveform.path.ecg",
            Self::Share => "square.and.arrow.up",
            Self::Bell => "bell",
            Self::Sun => "sun.max",
            Self::Moon => "moon",
            Self::Settings => "gearshape",
            Self::Close => "xmark",
            Self::Expand => "arrow.up.left.and.arrow.down.right",
            Self::Restore => "arrow.down.right.and.arrow.up.left",
            Self::Refresh => "arrow.clockwise",
            Self::Detach => "arrow.up.forward.square",
            Self::Dock => "arrow.down.backward.square",
            Self::Check => "checkmark.circle",
            Self::Globe => "globe",
            Self::ChevronRight => "chevron.right",
            Self::ChevronDown => "chevron.down",
            Self::ChevronUp => "chevron.up",
            Self::File => "doc",
            Self::HardDrive => "internaldrive",
            Self::Copy => "doc.on.doc",
            Self::Trash => "trash",
            Self::ExternalLink => "arrow.up.right.square",
            Self::Pause => "pause.fill",
            Self::Play => "play.fill",
            Self::Filter => "line.3.horizontal.decrease.circle",
            Self::Help => "questionmark.circle",
            Self::Plus => "plus",
            Self::Shield => "lock.shield",
        }
    }
}

const ATLAS_SIDE: usize = 1024;
const PAD: usize = 1;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    icon: Icon,
    pt_q: u16,
    scale_q: u16,
    dark: bool,
}

#[derive(Clone, Copy)]
struct Entry {
    uv: Rect,
    width_pt: f32,
    height_pt: f32,
}

struct SymbolAtlas {
    texture: TextureHandle,
    entries: FxHashMap<Key, Option<Entry>>,
    cursor_x: usize,
    cursor_y: usize,
    shelf_h: usize,
}

impl SymbolAtlas {
    fn new(ctx: &Context) -> Self {
        let blank = ColorImage::filled([ATLAS_SIDE, ATLAS_SIDE], Color32::TRANSPARENT);
        let texture = ctx.load_texture("folira-sf-symbols", blank, TextureOptions::LINEAR);
        Self {
            texture,
            entries: FxHashMap::default(),
            cursor_x: PAD,
            cursor_y: PAD,
            shelf_h: 0,
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.cursor_x = PAD;
        self.cursor_y = PAD;
        self.shelf_h = 0;
        let blank = ColorImage::filled([ATLAS_SIDE, ATLAS_SIDE], Color32::TRANSPARENT);
        self.texture.set(blank, TextureOptions::LINEAR);
    }

    fn get_or_rasterize(&mut self, key: Key) -> Option<Entry> {
        if let Some(&cached) = self.entries.get(&key) {
            return cached;
        }
        let pt = f32::from(key.pt_q) / 4.;
        let scale = f32::from(key.scale_q) / 100.;
        let Some(bitmap) = symbols::rasterize_sf_symbol(key.icon.sf_symbol(), pt, scale) else {
            self.entries.insert(key, None);
            return None;
        };
        let width = bitmap.width_px;
        let height = bitmap.height_px;
        if width + 2 * PAD > ATLAS_SIDE || height + 2 * PAD > ATLAS_SIDE {
            self.entries.insert(key, None);
            return None;
        }
        if self.cursor_x + width + PAD > ATLAS_SIDE {
            self.cursor_x = PAD;
            self.cursor_y += self.shelf_h + PAD;
            self.shelf_h = 0;
        }
        if self.cursor_y + height + PAD > ATLAS_SIDE {
            self.clear();
        }
        let origin_x = self.cursor_x;
        let origin_y = self.cursor_y;
        self.cursor_x += width + PAD;
        self.shelf_h = self.shelf_h.max(height);

        let mut pixels = Vec::with_capacity(width * height);
        for &raw in &bitmap.alpha {
            let alpha = if key.dark {
                let cov = f32::from(raw) / 255.;
                ((2. * cov - cov * cov) * 255.).round() as u8
            } else {
                raw
            };
            pixels.push(Color32::from_white_alpha(alpha));
        }
        self.texture.set_partial(
            [origin_x, origin_y],
            ColorImage {
                size: [width, height],
                source_size: vec2(width as f32, height as f32),
                pixels,
            },
            TextureOptions::LINEAR,
        );
        let side = ATLAS_SIDE as f32;
        let entry = Entry {
            uv: Rect::from_min_max(
                pos2(origin_x as f32 / side, origin_y as f32 / side),
                pos2(
                    (origin_x + width) as f32 / side,
                    (origin_y + height) as f32 / side,
                ),
            ),
            width_pt: bitmap.width_pt,
            height_pt: bitmap.height_pt,
        };
        self.entries.insert(key, Some(entry));
        Some(entry)
    }
}

fn with_atlas<R>(ctx: &Context, f: impl FnOnce(&mut SymbolAtlas) -> R) -> R {
    let id = Id::new("sf-symbol-atlas");
    let handle = if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<SymbolAtlas>>>(id)) {
        existing
    } else {
        let created = Arc::new(Mutex::new(SymbolAtlas::new(ctx)));
        ctx.data_mut(|d| {
            d.get_temp_mut_or_insert_with(id, || created.clone())
                .clone()
        })
    };
    let mut guard = handle.lock().expect("sf-symbol atlas lock");
    f(&mut guard)
}

pub fn icon(p: &Painter, r: Rect, which: Icon, color: Color32) {
    icon_transformed(p, r, which, color, 1., 0.);
}

/// Draw a native SF Symbol with GPU scale and rotation around `r.center()`.
pub fn icon_transformed(
    p: &Painter,
    r: Rect,
    which: Icon,
    color: Color32,
    draw_scale: f32,
    angle_rad: f32,
) {
    if color.a() == 0 || draw_scale <= 0.01 {
        return;
    }
    let ctx = p.ctx();
    let box_side = r.width().min(r.height()).max(8.);
    let point_size = (box_side * 0.78).clamp(8., 32.);
    let scale = ctx.pixels_per_point().max(1.);
    let key = Key {
        icon: which,
        pt_q: (point_size * 4.).round() as u16,
        scale_q: (scale * 100.).round() as u16,
        dark: palette(ctx).dark,
    };
    let rendered = with_atlas(ctx, |atlas| {
        let entry = atlas.get_or_rasterize(key)?;
        Some((atlas.texture.id(), entry))
    });
    if let Some((tex_id, entry)) = rendered {
        let max_dim = entry.width_pt.max(entry.height_pt).max(1.);
        let fit = (box_side / max_dim).min(1.08) * draw_scale;
        let draw_w = entry.width_pt * fit;
        let draw_h = entry.height_pt * fit;
        let quad = Rect::from_center_size(r.center(), vec2(draw_w, draw_h));
        let rect = if angle_rad.abs() < 0.001 && (draw_scale - 1.).abs() < 0.001 {
            Rect::from_min_size(
                pos2(
                    (quad.left() * scale).round() / scale,
                    (quad.top() * scale).round() / scale,
                ),
                quad.size(),
            )
        } else {
            quad
        };
        let mut mesh = Mesh::with_texture(tex_id);
        mesh.add_rect_with_uv(rect, entry.uv, color);
        if angle_rad.abs() >= 0.001 {
            mesh.rotate(egui::emath::Rot2::from_angle(angle_rad), r.center());
        }
        p.add(Shape::mesh(mesh));
    }
}

/// Load and cache the native macOS application bundle icon for `path`.
#[must_use]
pub fn file_icon_texture(ctx: &Context, path: &Path, size_pt: f32) -> Option<TextureHandle> {
    let scale = ctx.pixels_per_point().max(1.);
    let key = Id::new((
        "native-file-icon",
        path,
        (size_pt * 4.) as u16,
        (scale * 100.) as u16,
    ));
    if let Some(existing) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
        return Some(existing);
    }
    let bitmap = symbols::rasterize_file_icon(path, size_pt, scale)?;
    let image =
        ColorImage::from_rgba_premultiplied([bitmap.width_px, bitmap.height_px], &bitmap.rgba);
    let handle = ctx.load_texture(
        format!("file-icon-{}", path.display()),
        image,
        TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(key, handle.clone()));
    Some(handle)
}

/// Decode and cache embedded PNG/ICNS brand artwork at exact Retina display scale.
#[must_use]
pub fn image_bytes_texture(
    ctx: &Context,
    id_salt: impl std::hash::Hash,
    bytes: &[u8],
    size_pt: f32,
) -> Option<TextureHandle> {
    let scale = ctx.pixels_per_point().max(1.);
    let key = Id::new((
        "native-image-bytes",
        id_salt,
        (size_pt * 4.) as u16,
        (scale * 100.) as u16,
    ));
    if let Some(existing) = ctx.data(|d| d.get_temp::<TextureHandle>(key)) {
        return Some(existing);
    }
    let bitmap = symbols::rasterize_image_bytes(bytes, size_pt, scale)?;
    let image =
        ColorImage::from_rgba_premultiplied([bitmap.width_px, bitmap.height_px], &bitmap.rgba);
    let handle = ctx.load_texture(format!("img-{key:?}"), image, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(key, handle.clone()));
    Some(handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_resolves_to_native_sf_symbol_bitmap() {
        for glyph in Icon::ALL {
            let bmp =
                symbols::rasterize_sf_symbol(glyph.sf_symbol(), 14., 2.0).unwrap_or_else(|| {
                    panic!("missing SF Symbol for {glyph:?} ({})", glyph.sf_symbol())
                });
            assert!(
                bmp.alpha.iter().any(|&a| a > 32),
                "blank SF Symbol for {glyph:?} ({})",
                glyph.sf_symbol()
            );
        }
    }
}
