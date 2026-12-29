//! High-throughput single-atlas native macOS file, folder, volume, and `.app` icon renderer.
//!
//! Packs 16 pt list icons into one shared RGBA `TextureHandle` so multi-million-row tables stay
//! at 1 GPU draw call per pass. `.app` bundles, macOS packages, mounted volumes, and special
//! system/home folders are keyed by exact path; ordinary files share icons by lowercased
//! extension; plain directories share one native macOS folder glyph. Per-frame rasterization is
//! budgeted so rapid scrolling through `/Applications` stays locked at 120 FPS.

use super::{Icon, file_icon_texture, icon, sprites::SpriteAtlas};
use crate::{
    macos::symbols,
    tokens::{FileIconStyle, Radius, look, palette},
};
use egui::{Color32, ColorImage, Mesh, Painter, Rect, Shape, Ui, pos2, vec2};
use std::path::{Path, PathBuf};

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

type FileAtlas = SpriteAtlas<AtlasKey, (), 1024>;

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

fn classify_icon_key(path: &Path, is_dir: bool) -> (NativeIconKey, &Path) {
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if BUNDLE_EXTS.binary_search(&lower.as_str()).is_ok() {
            return (NativeIconKey::Path(path.to_path_buf()), path);
        }
        if !is_dir {
            return (NativeIconKey::Extension(lower), path);
        }
    }
    if is_dir {
        if is_special_directory(path) {
            return (NativeIconKey::Path(path.to_path_buf()), path);
        }
        return (NativeIconKey::GenericFolder, Path::new("/private/tmp"));
    }
    (
        NativeIconKey::GenericFile,
        Path::new("/.folira-generic-file-icon"),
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

    let resolved = FileAtlas::with(ctx, "folira-native-file-icons", |atlas| {
        let mut draw = |kind, path: &Path, budget| {
            atlas.lookup(
                ctx,
                AtlasKey {
                    kind,
                    pt_q,
                    scale_q,
                },
                budget,
                || {
                    let bitmap = symbols::rasterize_file_icon(path, side, scale)?;
                    let image = ColorImage::from_rgba_premultiplied(
                        [bitmap.width_px, bitmap.height_px],
                        &bitmap.rgba,
                    );
                    Some((image, ()))
                },
            )
        };
        draw(kind, source, Some(MAX_RASTERS_PER_PASS)).or_else(|| {
            if is_dir {
                draw(
                    NativeIconKey::GenericFolder,
                    Path::new("/private/tmp"),
                    None,
                )
            } else {
                draw(
                    NativeIconKey::GenericFile,
                    Path::new("/.folira-generic-file-icon"),
                    None,
                )
            }
        })
    });
    let Some((tex_id, uv, ())) = resolved else {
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
    fn icon_source_borrows_visible_paths_and_preserves_generic_fallbacks() {
        for (path, dir) in [
            ("/Applications/Folira.app", true),
            ("/Users/zack/Desktop", true),
            ("/sources/main.rs", false),
        ] {
            let path = Path::new(path);
            assert!(std::ptr::eq(classify_icon_key(path, dir).1, path));
        }
        assert_eq!(
            classify_icon_key(Path::new("/sources"), true).1,
            Path::new("/private/tmp")
        );
        assert_eq!(
            classify_icon_key(Path::new("/sources/README"), false).1,
            Path::new("/.folira-generic-file-icon")
        );
    }

    #[test]
    fn system_and_vector_icon_modes_render_distinct_textures() {
        let ctx = egui::Context::default();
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
