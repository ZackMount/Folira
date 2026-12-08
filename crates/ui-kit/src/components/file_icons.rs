//! High-throughput single-atlas native macOS file, folder, volume, and `.app` icon renderer.
//!
//! Packs 16 pt list icons into one shared RGBA `TextureHandle` so multi-million-row tables stay
//! at 1 GPU draw call per pass. `.app` bundles, macOS packages, mounted volumes, and special
//! system/home folders are keyed by exact path; ordinary files share icons by lowercased
//! extension; plain directories share one native macOS folder glyph. Per-frame rasterization is
//! budgeted so rapid scrolling through `/Applications` stays locked at 120 FPS.

use super::{Icon, file_icon_texture, icon};
use crate::{
    macos::symbols,
    tokens::{FileIconStyle, Radius, look, palette},
};
use egui::{
    Color32, ColorImage, Context, Id, Mesh, Painter, Rect, Shape, TextureHandle, TextureOptions,
    Ui, pos2, vec2,
};
use rustc_hash::FxHashMap;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const ATLAS_SIDE: usize = 1024;
const PAD: usize = 1;
const MAX_RASTERS_PER_PASS: u8 = 8;

/// macOS bundle / package extensions whose instances carry individual custom icons.
const BUNDLE_EXTS: &[&str] = &[
    "app",
    "appex",
    "band",
    "bundle",
    "fcpbundle",
    "framework",
    "icns",
    "ico",
    "imovielibrary",
    "kext",
    "key",
    "logicx",
    "macvm",
    "mpkg",
    "musiclibrary",
    "numbers",
    "pages",
    "photoslibrary",
    "pkg",
    "plugin",
    "prefpane",
    "pvm",
    "qlgenerator",
    "rtfd",
    "saver",
    "vmwarevm",
    "wdgt",
    "xcodeproj",
    "xcworkspace",
];

const SPECIAL_HOME_DIRS: &[&str] = &[
    "Applications",
    "Desktop",
    "Documents",
    "Downloads",
    "Library",
    "Movies",
    "Music",
    "Pictures",
    "Public",
    "Sites",
    ".Trash",
];

const SPECIAL_ROOT_DIRS: &[&str] = &["Applications", "Developer", "Library", "System", "Users"];

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum NativeIconKey {
    GenericFolder,
    GenericFile,
    Extension(String),
    Path(PathBuf),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct AtlasKey {
    kind: NativeIconKey,
    pt_q: u16,
    scale_q: u16,
}

#[derive(Clone, Copy)]
struct AtlasEntry {
    uv: Rect,
}

struct NativeIconAtlas {
    texture: TextureHandle,
    entries: FxHashMap<AtlasKey, Option<AtlasEntry>>,
    cursor_x: usize,
    cursor_y: usize,
    shelf_h: usize,
    last_pass: u64,
    rasters_this_pass: u8,
}

impl NativeIconAtlas {
    fn new(ctx: &Context) -> Self {
        let blank = ColorImage::filled([ATLAS_SIDE, ATLAS_SIDE], Color32::TRANSPARENT);
        let texture = ctx.load_texture("folira-native-file-icons", blank, TextureOptions::LINEAR);
        Self {
            texture,
            entries: FxHashMap::default(),
            cursor_x: PAD,
            cursor_y: PAD,
            shelf_h: 0,
            last_pass: 0,
            rasters_this_pass: 0,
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

    fn begin_pass(&mut self, pass: u64) {
        if self.last_pass != pass {
            self.last_pass = pass;
            self.rasters_this_pass = 0;
        }
    }

    fn lookup_or_rasterize(
        &mut self,
        ctx: &Context,
        key: AtlasKey,
        source_path: &Path,
        size_pt: f32,
        scale: f32,
        bypass_budget: bool,
    ) -> Option<AtlasEntry> {
        if let Some(&cached) = self.entries.get(&key) {
            return cached;
        }
        if !bypass_budget && self.rasters_this_pass >= MAX_RASTERS_PER_PASS {
            ctx.request_repaint();
            return None;
        }
        self.rasters_this_pass = self.rasters_this_pass.saturating_add(1);
        let Some(bitmap) = symbols::rasterize_file_icon(source_path, size_pt, scale) else {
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
        let ox = self.cursor_x;
        let oy = self.cursor_y;
        self.cursor_x += width + PAD;
        self.shelf_h = self.shelf_h.max(height);

        let image = ColorImage::from_rgba_premultiplied([width, height], &bitmap.rgba);
        self.texture
            .set_partial([ox, oy], image, TextureOptions::LINEAR);
        let side = ATLAS_SIDE as f32;
        let entry = AtlasEntry {
            uv: Rect::from_min_max(
                pos2(ox as f32 / side, oy as f32 / side),
                pos2((ox + width) as f32 / side, (oy + height) as f32 / side),
            ),
        };
        self.entries.insert(key, Some(entry));
        Some(entry)
    }
}

fn with_atlas<R>(ctx: &Context, f: impl FnOnce(&mut NativeIconAtlas) -> R) -> R {
    let id = Id::new("folira-native-file-icon-atlas");
    let handle = if let Some(existing) = ctx.data(|d| d.get_temp::<Arc<Mutex<NativeIconAtlas>>>(id))
    {
        existing
    } else {
        let created = Arc::new(Mutex::new(NativeIconAtlas::new(ctx)));
        ctx.data_mut(|d| {
            d.get_temp_mut_or_insert_with(id, || created.clone())
                .clone()
        })
    };
    let pass = ctx.cumulative_pass_nr();
    let mut guard = handle.lock().expect("native file icon atlas lock");
    guard.begin_pass(pass);
    f(&mut guard)
}

fn is_special_directory(path: &Path) -> bool {
    let mut comps = path.components();
    let Some(std::path::Component::RootDir) = comps.next() else {
        return false;
    };
    let Some(std::path::Component::Normal(first)) = comps.next() else {
        return true; // `/` boot volume root
    };
    let first = first.to_string_lossy();
    let Some(std::path::Component::Normal(second)) = comps.next() else {
        return SPECIAL_ROOT_DIRS.iter().any(|&d| d == first);
    };
    if first == "Volumes" {
        return comps.next().is_none();
    }
    if first == "Users" {
        let Some(std::path::Component::Normal(third)) = comps.next() else {
            return second != "Shared";
        };
        if comps.next().is_none() {
            let third = third.to_string_lossy();
            return SPECIAL_HOME_DIRS.iter().any(|&d| d == third);
        }
    }
    false
}

fn classify_icon_key(path: &Path, is_dir: bool) -> (NativeIconKey, PathBuf) {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if BUNDLE_EXTS.binary_search(&lower.as_str()).is_ok() {
            return (NativeIconKey::Path(path.to_path_buf()), path.to_path_buf());
        }
        if !is_dir {
            return (NativeIconKey::Extension(lower), path.to_path_buf());
        }
    }
    if is_dir {
        if is_special_directory(path) {
            return (NativeIconKey::Path(path.to_path_buf()), path.to_path_buf());
        }
        return (NativeIconKey::GenericFolder, PathBuf::from("/private/tmp"));
    }
    (
        NativeIconKey::GenericFile,
        PathBuf::from("/.folira-generic-file-icon"),
    )
}

/// Paint a vector SF Symbol fallback icon for a filesystem entry.
pub fn paint_vector_entry_icon(painter: &Painter, rect: Rect, is_dir: bool, in_trash: bool) {
    let p = palette(painter.ctx());
    let color = if in_trash {
        p.red
    } else if is_dir {
        p.blue
    } else {
        p.overlay
    };
    icon(
        painter,
        rect,
        if is_dir { Icon::Folder } else { Icon::File },
        color,
    );
}

/// Paint a file, folder, volume, or `.app` icon inside `rect`, automatically following
/// `theme::look(ctx).file_icons` (`FileIconStyle::System` vs `FileIconStyle::Vector`).
pub fn paint_entry_icon(painter: &Painter, rect: Rect, path: &Path, is_dir: bool, in_trash: bool) {
    let ctx = painter.ctx();
    if look(ctx).file_icons == FileIconStyle::Vector {
        paint_vector_entry_icon(painter, rect, is_dir, in_trash);
        return;
    }
    let side = rect.width().min(rect.height()).clamp(10., 32.).round();
    let scale = ctx.pixels_per_point().max(1.);
    let pt_q = (side * 4.).round() as u16;
    let scale_q = (scale * 100.).round() as u16;
    let (kind, source) = classify_icon_key(path, is_dir);

    let resolved = with_atlas(ctx, |atlas| {
        let primary = atlas.lookup_or_rasterize(
            ctx,
            AtlasKey {
                kind,
                pt_q,
                scale_q,
            },
            &source,
            side,
            scale,
            false,
        );
        let entry = primary.or_else(|| {
            let (fb_kind, fb_path) = if is_dir {
                (NativeIconKey::GenericFolder, Path::new("/private/tmp"))
            } else {
                (
                    NativeIconKey::GenericFile,
                    Path::new("/.folira-generic-file-icon"),
                )
            };
            atlas.lookup_or_rasterize(
                ctx,
                AtlasKey {
                    kind: fb_kind,
                    pt_q,
                    scale_q,
                },
                fb_path,
                side,
                scale,
                true,
            )
        })?;
        Some((atlas.texture.id(), entry.uv))
    });

    let Some((tex_id, uv)) = resolved else {
        paint_vector_entry_icon(painter, rect, is_dir, in_trash);
        return;
    };
    let left = ((rect.center().x - side * 0.5) * scale).round() / scale;
    let top = ((rect.center().y - side * 0.5) * scale).round() / scale;
    let draw_rect = Rect::from_min_size(pos2(left, top), vec2(side, side));
    let tint = if in_trash {
        Color32::from_white_alpha(150)
    } else {
        Color32::WHITE
    };
    let mut mesh = Mesh::with_texture(tex_id);
    mesh.add_rect_with_uv(draw_rect, uv, tint);
    painter.add(Shape::mesh(mesh));
}

/// Paint a crisp large preview icon (e.g. `40 pt` in the Inspector header) following
/// `theme::look(ctx).file_icons`. Always fetches the exact path icon via `NSWorkspace` in
/// `System` mode so `.app` bundles, volumes, and documents render at full Retina fidelity.
pub fn paint_entry_hero_icon(
    ui: &mut Ui,
    path: &Path,
    is_dir: bool,
    in_trash: bool,
    size_pt: f32,
) -> Rect {
    let side = size_pt.clamp(24., 64.);
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), egui::Sense::hover());
    let ctx = ui.ctx();
    let p = palette(ctx);
    if look(ctx).file_icons == FileIconStyle::System
        && let Some(tex) = file_icon_texture(ctx, path, side)
    {
        let tint = if in_trash {
            Color32::from_white_alpha(160)
        } else {
            Color32::WHITE
        };
        let mut mesh = Mesh::with_texture(tex.id());
        mesh.add_rect_with_uv(rect, Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)), tint);
        ui.painter().add(Shape::mesh(mesh));
        return rect;
    }
    ui.painter().rect(
        rect,
        Radius::CARD,
        p.mantle,
        (1., p.surface0),
        egui::StrokeKind::Inside,
    );
    paint_vector_entry_icon(ui.painter(), rect.shrink(side * 0.22), is_dir, in_trash);
    rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokens::{Accent, Look, Palette, apply};

    #[test]
    fn bundle_exts_remain_sorted_for_binary_search() {
        assert!(BUNDLE_EXTS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn classifies_apps_special_folders_extensions_and_plain_dirs() {
        assert!(matches!(
            classify_icon_key(Path::new("/Applications/Folira.app"), true).0,
            NativeIconKey::Path(_)
        ));
        assert!(matches!(
            classify_icon_key(Path::new("/Users/zack/Desktop"), true).0,
            NativeIconKey::Path(_)
        ));
        assert!(matches!(
            classify_icon_key(Path::new("/Volumes/Backup"), true).0,
            NativeIconKey::Path(_)
        ));
        assert_eq!(
            classify_icon_key(Path::new("/Users/zack/work/foo"), true).0,
            NativeIconKey::GenericFolder
        );
        assert_eq!(
            classify_icon_key(Path::new("/Users/zack/work/Main.RS"), false).0,
            NativeIconKey::Extension("rs".into())
        );
        assert_eq!(
            classify_icon_key(Path::new("/Users/zack/work/Makefile"), false).0,
            NativeIconKey::GenericFile
        );
    }

    #[test]
    fn system_and_vector_icon_modes_render_distinct_textures() {
        let ctx = Context::default();
        let app_path = Path::new("/System/Applications/Finder.app");

        let render_mode = |style: FileIconStyle| -> Vec<egui::TextureId> {
            apply(
                &ctx,
                Look {
                    file_icons: style,
                    ..Look::default()
                },
                Palette::new(false, Accent::Monochrome),
            );
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(200., 100.))),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        let r = Rect::from_min_size(pos2(8., 8.), vec2(16., 16.));
                        paint_entry_icon(ui.painter(), r, app_path, true, false);
                        let _ = paint_entry_hero_icon(ui, app_path, true, false, 40.);
                    });
                },
            );
            out.shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    Shape::Mesh(m) if m.texture_id != egui::TextureId::default() => {
                        Some(m.texture_id)
                    }
                    _ => None,
                })
                .collect()
        };

        let sys_tex = render_mode(FileIconStyle::System);
        let vec_tex = render_mode(FileIconStyle::Vector);
        assert!(
            sys_tex.len() >= 2,
            "expected native list + hero icon meshes"
        );
        assert!(
            vec_tex.len() >= 2,
            "expected vector list + hero icon meshes"
        );
        assert_ne!(
            sys_tex[0], vec_tex[0],
            "System mode must use native RGBA icon atlas while Vector uses SF Symbol atlas"
        );
    }
}
