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
    Plug,
    Bell,
    Sun,
    Moon,
    Settings,
    Close,
    Expand,
    Restore,
    Refresh,
    Restart,
    PauseCircle,
    Detach,
    Dock,
    Check,
    Globe,
    ChevronLeft,
    ChevronRight,
    ChevronDown,
    ChevronUp,
    File,
    HardDrive,
    Copy,
    Cut,
    Paste,
    Trash,
    ExternalLink,
    Pause,
    Play,
    Filter,
    Help,
    Plus,
    Shield,
    Access,
    AlertTriangle,
    Exclude,
    PutBack,
    Bookmark,
    History,
    Tab,
    Return,
    Export,
    Target,
    Edit,
    BookmarkAdd,
    More,
}

impl Icon {
    pub const ALL: [Self; 52] = [
        Self::Search,
        Self::Grid,
        Self::Stack,
        Self::Folder,
        Self::Info,
        Self::Pulse,
        Self::Share,
        Self::Plug,
        Self::Bell,
        Self::Sun,
        Self::Moon,
        Self::Settings,
        Self::Close,
        Self::Expand,
        Self::Restore,
        Self::Refresh,
        Self::Restart,
        Self::PauseCircle,
        Self::Detach,
        Self::Dock,
        Self::Check,
        Self::Globe,
        Self::ChevronLeft,
        Self::ChevronRight,
        Self::ChevronDown,
        Self::ChevronUp,
        Self::File,
        Self::HardDrive,
        Self::Copy,
        Self::Cut,
        Self::Paste,
        Self::Trash,
        Self::ExternalLink,
        Self::Pause,
        Self::Play,
        Self::Filter,
        Self::Help,
        Self::Plus,
        Self::Shield,
        Self::Access,
        Self::AlertTriangle,
        Self::Exclude,
        Self::PutBack,
        Self::Bookmark,
        Self::History,
        Self::Tab,
        Self::Return,
        Self::Export,
        Self::Target,
        Self::Edit,
        Self::BookmarkAdd,
        Self::More,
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
            Self::Plug => "powerplug",
            Self::Bell => "bell",
            Self::Sun => "sun.max",
            Self::Moon => "moon",
            Self::Settings => "gearshape",
            Self::Close => "xmark",
            Self::Expand => "arrow.up.left.and.arrow.down.right",
            Self::Restore => "arrow.down.right.and.arrow.up.left",
            Self::Refresh => "arrow.clockwise",
            Self::Restart => "power",
            Self::PauseCircle => "pause.circle.fill",
            Self::Detach => "arrow.up.forward.square",
            Self::Dock => "arrow.down.backward.square",
            Self::Check => "checkmark.circle",
            Self::Globe => "globe",
            Self::ChevronLeft => "chevron.left",
            Self::ChevronRight => "chevron.right",
            Self::ChevronDown => "chevron.down",
            Self::ChevronUp => "chevron.up",
            Self::File => "doc",
            Self::HardDrive => "internaldrive",
            Self::Copy => "doc.on.doc",
            Self::Cut => "scissors",
            Self::Paste => "doc.on.clipboard",
            Self::Trash => "trash",
            Self::ExternalLink => "arrow.up.right.square",
            Self::Pause => "pause.fill",
            Self::Play => "play.fill",
            Self::Filter => "line.3.horizontal.decrease.circle",
            Self::Help => "questionmark.circle",
            Self::Plus => "plus",
            Self::Shield => "lock.shield",
            Self::Access => "person.badge.key",
            Self::AlertTriangle => "exclamationmark.triangle",
            Self::Exclude => "nosign",
            Self::Bookmark => "bookmark",
            Self::History => "clock.arrow.circlepath",
            Self::Tab => "arrow.right.to.line",
            Self::Return => "return",
            Self::Export => "square.and.arrow.down",
            Self::Target => "scope",
            Self::Edit => "pencil",
            Self::BookmarkAdd => "bookmark.fill",
            Self::More => "ellipsis.circle",
            Self::PutBack => "arrow.uturn.backward",
        }
    }
}

const ATLAS_SIDE: usize = 512;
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
    ink_width_pt: f32,
    ink_height_pt: f32,
    ink_bottom_from_top_pt: f32,
    ink_center_y_pt: f32,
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
            ink_width_pt: bitmap.ink_width_pt,
            ink_height_pt: bitmap.ink_height_pt,
            ink_bottom_from_top_pt: bitmap.ink_bottom_from_top_pt,
            ink_center_y_pt: bitmap.ink_center_y_pt,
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

/// Measure the visual ink width of `which` when scaled to `target_ink_h` points tall.
#[must_use]
pub fn icon_fitted_width(ctx: &Context, target_ink_h: f32, which: Icon) -> f32 {
    let target_ink_h = target_ink_h.max(6.);
    let point_size = (target_ink_h * 1.15).clamp(8., 32.);
    let scale = ctx.pixels_per_point().max(1.);
    let key = Key {
        icon: which,
        pt_q: (point_size * 4.).round() as u16,
        scale_q: (scale * 100.).round() as u16,
        dark: palette(ctx).dark,
    };
    with_atlas(ctx, |atlas| {
        atlas.get_or_rasterize(key).map_or(target_ink_h, |entry| {
            let fit = target_ink_h / entry.ink_height_pt.max(1.);
            (entry.ink_width_pt * fit).ceil().max(6.)
        })
    })
}

/// Draw `which` scaled so its actual rasterized ink height equals `target_ink_h` points, with
/// its flat bottom ink edge anchored at `baseline_y + bottom_offset_pt` on the physical pixel grid
/// (matching native macOS Finder `NSPathControl` baseline alignment).
pub fn icon_on_baseline(
    p: &Painter,
    center_x: f32,
    baseline_y: f32,
    target_ink_h: f32,
    bottom_offset_pt: f32,
    which: Icon,
    color: Color32,
) {
    if color.a() == 0 {
        return;
    }
    let ctx = p.ctx();
    let target_ink_h = target_ink_h.max(6.);
    let point_size = (target_ink_h * 1.15).clamp(8., 32.);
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
        let fit = target_ink_h / entry.ink_height_pt.max(1.);
        let draw_w = entry.width_pt * fit;
        let draw_h = entry.height_pt * fit;
        let left = ((center_x - draw_w * 0.5) * scale).round() / scale;
        let top = ((baseline_y + bottom_offset_pt - entry.ink_bottom_from_top_pt * fit) * scale)
            .round()
            / scale;
        let rect = Rect::from_min_size(pos2(left, top), vec2(draw_w, draw_h));
        let mut mesh = Mesh::with_texture(tex_id);
        mesh.add_rect_with_uv(rect, entry.uv, color);
        p.add(Shape::mesh(mesh));
    }
}

/// Draw `which` scaled so its actual rasterized ink height equals `target_ink_h` points, with
/// its optical vertical midpoint locked onto `center.y` on the physical pixel grid.
pub fn icon_fitted_ink(
    p: &Painter,
    center: egui::Pos2,
    target_ink_h: f32,
    which: Icon,
    color: Color32,
) {
    if color.a() == 0 {
        return;
    }
    let ctx = p.ctx();
    let target_ink_h = target_ink_h.max(6.);
    let point_size = (target_ink_h * 1.15).clamp(8., 32.);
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
        let fit = target_ink_h / entry.ink_height_pt.max(1.);
        let draw_w = entry.width_pt * fit;
        let draw_h = entry.height_pt * fit;
        let left = ((center.x - draw_w * 0.5) * scale).round() / scale;
        let top = ((center.y - entry.ink_center_y_pt * fit) * scale).round() / scale;
        let rect = Rect::from_min_size(pos2(left, top), vec2(draw_w, draw_h));
        let mut mesh = Mesh::with_texture(tex_id);
        mesh.add_rect_with_uv(rect, entry.uv, color);
        p.add(Shape::mesh(mesh));
    }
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
    let point_size = (box_side * 0.82).clamp(8., 32.);
    let scale = ctx.pixels_per_point().max(1.);
    let static_draw = angle_rad.abs() < 0.001 && (draw_scale - 1.).abs() < 0.001;
    let key = Key {
        icon: which,
        pt_q: (point_size * 4.).round() as u16,
        scale_q: (scale * 100.).round() as u16,
        dark: palette(ctx).dark,
    };
    let mut rendered = with_atlas(ctx, |atlas| {
        let entry = atlas.get_or_rasterize(key)?;
        Some((atlas.texture.id(), entry))
    });
    if static_draw && let Some((_, entry)) = rendered {
        let max_dim = entry.width_pt.max(entry.height_pt).max(1.);
        if max_dim > box_side {
            let shrunk_pt = (point_size * (box_side / max_dim)).clamp(8., 32.);
            let shrunk_key = Key {
                pt_q: (shrunk_pt * 4.).floor() as u16,
                ..key
            };
            if shrunk_key != key {
                rendered = with_atlas(ctx, |atlas| {
                    let entry = atlas.get_or_rasterize(shrunk_key)?;
                    Some((atlas.texture.id(), entry))
                });
            }
        }
    }
    if let Some((tex_id, entry)) = rendered {
        let max_dim = entry.width_pt.max(entry.height_pt).max(1.);
        // Never upscale a rasterized SF Symbol past 1:1 texel resolution; bilinear upscaling
        // smears 1px strokes (`info.circle`, `magnifyingglass`, `gearshape`) across pixels.
        let fit = (box_side / max_dim).min(1.0) * draw_scale;
        let draw_w = entry.width_pt * fit;
        let draw_h = entry.height_pt * fit;
        // Anchor actual symbol ink midpoint to `r.center().y` so baseline-padded SF Symbols
        // never float vertically relative to adjacent CoreText labels.
        let left = r.center().x - draw_w * 0.5;
        let top = r.center().y - entry.ink_center_y_pt * fit;
        let quad = Rect::from_min_size(pos2(left, top), vec2(draw_w, draw_h));
        let rect = if static_draw {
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

#[derive(Clone, Default)]
struct Icons {
    recent: std::collections::VecDeque<(Id, TextureHandle)>,
    retired: Vec<TextureHandle>,
    pass: u64,
}

/// # Panics
/// Panics if the texture cache invariants fail.
///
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
    let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let cache = Id::new("native-file-icon-lru");
    if let Some(existing) = ctx.data_mut(|d| {
        let icons = d.get_temp_mut_or_default::<Icons>(cache);
        if icons.pass != pass {
            icons.retired.clear();
            icons.pass = pass;
        }
        let i = icons.recent.iter().position(|(id, _)| *id == key)?;
        let pair = icons.recent.remove(i).expect("cached icon");
        let handle = pair.1.clone();
        icons.recent.push_back(pair);
        Some(handle)
    }) {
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
    ctx.data_mut(|d| {
        let icons = d.get_temp_mut_or_default::<Icons>(cache);
        if icons.recent.len() == 256 {
            icons
                .retired
                .push(icons.recent.pop_front().expect("full cache").1);
        }
        icons.recent.push_back((key, handle.clone()));
    });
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

    #[test]
    fn sf_symbols_center_ink_vertically() {
        let scale = 2.0_f32;
        let target_center_y = 20.0_f32;
        for glyph in Icon::ALL {
            let mut pt = 16.0 * 0.82;
            let mut bmp = symbols::rasterize_sf_symbol(glyph.sf_symbol(), pt, scale).unwrap();
            let max_dim = bmp.width_pt.max(bmp.height_pt).max(1.);
            if max_dim > 16.0 {
                pt = ((pt * (16.0 / max_dim)).clamp(8., 32.) * 4.).floor() / 4.;
                bmp = symbols::rasterize_sf_symbol(glyph.sf_symbol(), pt, scale).unwrap();
            }
            assert!(
                (bmp.width_pt * scale - bmp.width_px as f32).abs() < 1e-3
                    && (bmp.height_pt * scale - bmp.height_px as f32).abs() < 1e-3,
                "SF Symbol {glyph:?} bitmap must map 1:1 to physical pixels"
            );
            let (mut min_y, mut max_y) = (bmp.height_px, 0usize);
            let (mut wsum, mut ywsum) = (0.0_f64, 0.0_f64);
            for y in 0..bmp.height_px {
                let mut row_ink = 0.0_f64;
                for &a in &bmp.alpha[y * bmp.width_px..(y + 1) * bmp.width_px] {
                    if a >= 24 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                    if a > 0 {
                        row_ink += f64::from(a);
                    }
                }
                if row_ink > 0.0 {
                    wsum += row_ink;
                    ywsum += (y as f64 + 0.5) * row_ink;
                }
            }
            let max_dim = bmp.width_pt.max(bmp.height_pt).max(1.);
            let fit = (16.0 / max_dim).min(1.0);
            let draw_top = ((target_center_y - bmp.ink_center_y_pt * fit) * scale).round() / scale;
            let bbox_mid_pt = f32::midpoint(min_y as f32, (max_y + 1) as f32) / scale;
            let centroid_pt = (ywsum / wsum) as f32 / scale;
            let ink_mid_pt = f32::midpoint(bbox_mid_pt, centroid_pt);
            let rendered_ink_mid = draw_top + ink_mid_pt * fit;
            let err_px = (rendered_ink_mid - target_center_y) * scale;
            assert!(
                err_px.abs() <= 0.55,
                "SF Symbol {glyph:?} ({}) drifted {err_px:+.2}px from target center",
                glyph.sf_symbol()
            );
        }
    }

    #[test]
    fn breadcrumb_icons_and_latin_text_share_pixel_baseline_and_optical_center() {
        use crate::macos::text::{FontStyle, font_metrics, rasterize_line};
        let scale = 2.0_f32;
        let center_y = 20.0_f32;
        let font_pt = 11.5_f32;
        let m = font_metrics(FontStyle::Regular, font_pt, true);
        let cap_h = m.cap_height;
        let baseline_y =
            ((center_y + f32::midpoint(cap_h, m.x_height) * 0.5) * scale).round() / scale;

        // Every breadcrumb label (slash, mixed-case, bold last, mono size) shares ONE exact baseline.
        for (sample, style) in [
            ("/", FontStyle::Regular),
            ("Users", FontStyle::Regular),
            ("zack", FontStyle::Regular),
            ("Parallels", FontStyle::Regular),
            ("Windows 11-0.hdd", FontStyle::Semibold),
            ("· 91.1 GB", FontStyle::Mono),
        ] {
            let r = rasterize_line(sample, style, font_pt, true, None, None, scale);
            let draw_top = ((baseline_y - r.baseline_from_top_pt) * scale).round() / scale;
            let actual_baseline = draw_top + r.baseline_from_top_pt;
            let diff_px = (actual_baseline - baseline_y) * scale;
            assert!(
                diff_px.abs() <= 0.5,
                "breadcrumb label '{sample}' baseline drifted {diff_px:+.2}px"
            );
        }

        // Drive & Folder flat bottoms must rest flush on `baseline_y` (±0.5px), matching Finder.
        for (glyph, mult, bottom_off) in [
            (Icon::HardDrive, 1.05_f32, 0.0_f32),
            (Icon::Folder, 1.14_f32, 0.0_f32),
            (Icon::File, 1.18_f32, 0.5_f32),
        ] {
            let target_h = cap_h * mult;
            let pt = (target_h * 1.15).clamp(8., 32.);
            let bmp = symbols::rasterize_sf_symbol(glyph.sf_symbol(), pt, scale).unwrap();
            let fit = target_h / bmp.ink_height_pt.max(1.);
            let draw_top = ((baseline_y + bottom_off - bmp.ink_bottom_from_top_pt * fit) * scale)
                .round()
                / scale;
            let ink_bottom = draw_top + bmp.ink_bottom_from_top_pt * fit;
            let err_px = (ink_bottom - (baseline_y + bottom_off)) * scale;
            assert!(
                err_px.abs() <= 0.55,
                "{glyph:?} bottom drifted {err_px:+.2}px from baseline target"
            );
        }

        // Chevron optical center locks dead-center onto `baseline_y - cap_h * 0.5`.
        let chev_h = cap_h * 0.78;
        let chev_bmp = symbols::rasterize_sf_symbol(
            Icon::ChevronRight.sf_symbol(),
            (chev_h * 1.15).clamp(8., 32.),
            scale,
        )
        .unwrap();
        let fit = chev_h / chev_bmp.ink_height_pt.max(1.);
        let chev_target_y = baseline_y - cap_h * 0.5;
        let draw_top = ((chev_target_y - chev_bmp.ink_center_y_pt * fit) * scale).round() / scale;
        let chev_mid = draw_top + chev_bmp.ink_center_y_pt * fit;
        assert!(
            ((chev_mid - chev_target_y) * scale).abs() <= 0.55,
            "chevron drifted from cap-center"
        );
    }

    #[test]
    fn multilingual_text_aligns_on_optical_center() {
        use crate::macos::text::{FontStyle, Pixels, rasterize_line};
        let scale = 2.0_f32;
        let target_center_y = 20.0_f32;
        for (label, style, size, max_err_px) in [
            ("检查器", FontStyle::Semibold, 13.0, 0.75),
            ("简体中文", FontStyle::Regular, 13.0, 0.75),
            ("繁體中文", FontStyle::Regular, 13.0, 0.75),
            ("日本語", FontStyle::Regular, 13.0, 0.75),
            ("ボリュームとフィルタ", FontStyle::Semibold, 13.0, 0.75),
            ("한국어", FontStyle::Regular, 13.0, 0.75),
            ("볼륨 및 필터", FontStyle::Semibold, 13.0, 0.75),
            ("软件更新", FontStyle::Semibold, 15.0, 0.75),
            ("/", FontStyle::Semibold, 13.0, 0.55),
            ("/", FontStyle::Regular, 13.0, 0.55),
            (".*", FontStyle::Mono, 12.5, 0.55),
            ("HMNO", FontStyle::Semibold, 13.0, 0.75),
            ("Search", FontStyle::Semibold, 13.0, 0.75),
            ("Inspector", FontStyle::Semibold, 13.0, 1.0),
            ("AmatsukaM", FontStyle::Semibold, 13.0, 0.75),
            ("Deutsch", FontStyle::Regular, 13.0, 0.75),
            ("Español", FontStyle::Regular, 13.0, 1.0),
            ("Français", FontStyle::Regular, 13.0, 1.25),
        ] {
            let r = rasterize_line(label, style, size, true, None, None, scale);
            let Pixels::Gray(cov) = &r.pixels else {
                panic!("expected gray bitmap for {label}");
            };
            let (mut min_y, mut max_y) = (r.height_px, 0usize);
            let (mut wsum, mut ywsum) = (0.0_f64, 0.0_f64);
            for y in 0..r.height_px {
                let mut row_ink = 0.0_f64;
                for &a in &cov[y * r.width_px..(y + 1) * r.width_px] {
                    if a >= 24 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                    if a > 0 {
                        row_ink += f64::from(a);
                    }
                }
                if row_ink > 0.0 {
                    wsum += row_ink;
                    ywsum += (y as f64 + 0.5) * row_ink;
                }
            }
            let draw_top = ((target_center_y - r.optical_mid_from_top_pt) * scale).round() / scale;
            let bbox_mid = draw_top + f32::midpoint(min_y as f32, (max_y + 1) as f32) / scale;
            let centroid = draw_top + (ywsum / wsum) as f32 / scale;
            let optical_mid = f32::midpoint(bbox_mid, centroid);
            let err_px = (optical_mid - target_center_y) * scale;
            assert!(
                err_px.abs() <= max_err_px,
                "text '{label}' ({size}pt) optical center drifted {err_px:+.2}px (limit ±{max_err_px}px)"
            );
        }
    }
}
