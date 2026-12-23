use super::sprites::SpriteAtlas;
use crate::{macos::symbols, tokens::palette};
use egui::{
    Color32, ColorImage, Context, Id, Mesh, Painter, Rect, Shape, TextureHandle, TextureOptions,
    pos2, vec2,
};
use std::path::Path;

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
    Sliders,
    Calendar,
    Minus,
    Redo,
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
    pub const ALL: [Self; 56] = [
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
        Self::Sliders,
        Self::Calendar,
        Self::Minus,
        Self::Redo,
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
            Self::Sliders => "slider.horizontal.3",
            Self::Calendar => "calendar",
            Self::Minus => "minus",
            Self::Redo => "arrow.uturn.forward",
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Key {
    icon: Icon,
    pt_q: u16,
    scale_q: u16,
    dark: bool,
}

#[derive(Clone, Copy)]
struct Metrics {
    size: egui::Vec2,
    ink: egui::Vec2,
    bottom: f32,
    center: egui::Vec2,
}

type SymbolAtlas = SpriteAtlas<Key, Metrics, 512>;

fn symbol(ctx: &Context, key: Key) -> Option<(egui::TextureId, Rect, Metrics)> {
    SymbolAtlas::with(ctx, "folira-sf-symbols", |atlas| {
        atlas.lookup(ctx, key, None, || {
            let pt = f32::from(key.pt_q) / 4.;
            let scale = f32::from(key.scale_q) / 100.;
            let bitmap = symbols::rasterize_sf_symbol(key.icon.sf_symbol(), pt, scale)?;
            let pixels = bitmap
                .alpha
                .iter()
                .map(|&raw| {
                    let alpha = if key.dark {
                        let cov = f32::from(raw) / 255.;
                        ((2. * cov - cov * cov) * 255.).round() as u8
                    } else {
                        raw
                    };
                    Color32::from_white_alpha(alpha)
                })
                .collect();
            let image = ColorImage::new([bitmap.width_px, bitmap.height_px], pixels);
            let metrics = Metrics {
                size: vec2(bitmap.width_pt, bitmap.height_pt),
                ink: vec2(bitmap.ink_width_pt, bitmap.ink_height_pt),
                bottom: bitmap.ink_bottom_from_top_pt,
                center: vec2(bitmap.ink_center_x_pt, bitmap.ink_center_y_pt),
            };
            Some((image, metrics))
        })
    })
}

fn symbol_key(ctx: &Context, icon: Icon, points: f32) -> Key {
    Key {
        icon,
        pt_q: (points * 4.).round() as u16,
        scale_q: (ctx.pixels_per_point().max(1.) * 100.).round() as u16,
        dark: palette(ctx).dark,
    }
}

fn fitted(
    ctx: &Context,
    height: f32,
    which: Icon,
) -> Option<(egui::TextureId, Rect, Metrics, f32)> {
    let height = height.max(6.);
    let (texture, uv, metrics) =
        symbol(ctx, symbol_key(ctx, which, (height * 1.15).clamp(8., 32.)))?;
    Some((texture, uv, metrics, height / metrics.ink.y.max(1.)))
}

#[must_use]
pub fn icon_fitted_width(ctx: &Context, target_ink_h: f32, which: Icon) -> f32 {
    fitted(ctx, target_ink_h, which).map_or(target_ink_h.max(6.), |(_, _, m, k)| {
        (m.ink.x * k).ceil().max(6.)
    })
}

fn paint_fitted(
    p: &Painter,
    anchor: egui::Pos2,
    height: f32,
    which: Icon,
    color: Color32,
    align: impl FnOnce(Metrics) -> f32,
) {
    if color.a() == 0 {
        return;
    }
    if let Some((texture, uv, entry, fit)) = fitted(p.ctx(), height, which) {
        let scale = p.ctx().pixels_per_point().max(1.);
        let size = entry.size * fit;
        let origin = anchor - vec2(entry.center.x, align(entry)) * fit;
        let rect = Rect::from_min_size((origin * scale).round() / scale, size);
        let mut mesh = Mesh::with_texture(texture);
        mesh.add_rect_with_uv(rect, uv, color);
        p.add(Shape::mesh(mesh));
    }
}

pub fn icon_on_baseline(
    p: &Painter,
    center_x: f32,
    baseline_y: f32,
    target_ink_h: f32,
    bottom_offset_pt: f32,
    which: Icon,
    color: Color32,
) {
    paint_fitted(
        p,
        pos2(center_x, baseline_y + bottom_offset_pt),
        target_ink_h,
        which,
        color,
        |m| m.bottom,
    );
}

pub fn icon_fitted_ink(
    p: &Painter,
    center: egui::Pos2,
    target_ink_h: f32,
    which: Icon,
    color: Color32,
) {
    paint_fitted(p, center, target_ink_h, which, color, |m| m.center.y);
}

fn icon_bitmap(
    ctx: &Context,
    which: Icon,
    box_side: f32,
) -> Option<(egui::TextureId, Rect, Metrics)> {
    let point_size = (box_side * 0.82).clamp(8., 32.);
    let key = symbol_key(ctx, which, point_size);
    let mut rendered = symbol(ctx, key);
    // Use the same raster size throughout a rotation, including its final frame.
    if let Some((_, _, entry)) = rendered {
        let max_dim = entry.size.max_elem().max(1.);
        if max_dim > box_side {
            let shrunk_pt = (point_size * (box_side / max_dim)).clamp(8., 32.);
            let shrunk_key = Key {
                pt_q: (shrunk_pt * 4.).floor() as u16,
                ..key
            };
            if shrunk_key != key {
                rendered = symbol(ctx, shrunk_key);
            }
        }
    }
    rendered
}

/// Reuse the first natural repaints for navigation symbols and captions. Never request
/// an extra frame, and never add work to the initial window paint.
pub fn prepare_navigation<'a>(
    ctx: &Context,
    mut icons: impl Iterator<Item = Icon>,
    mut labels: impl Iterator<Item = (&'a str, bool)>,
) {
    let Some(slot) = ctx.cumulative_pass_nr().checked_sub(1) else {
        return;
    };
    if icons.size_hint().1.is_none_or(|n| slot < n as u64)
        && let Some(icon) = icons.nth(slot as usize)
    {
        icon_bitmap(ctx, icon, crate::tokens::ICON);
    }
    if labels.size_hint().1.is_none_or(|n| slot < n as u64)
        && let Some((label, strong)) = labels.nth(slot as usize)
    {
        crate::text::prepare_navigation_label(ctx, label, strong);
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
    let scale = ctx.pixels_per_point().max(1.);
    let rendered = icon_bitmap(ctx, which, box_side);
    if let Some((tex_id, uv, entry)) = rendered {
        let max_dim = entry.size.max_elem().max(1.);
        // Never upscale a rasterized SF Symbol past 1:1 texel resolution; bilinear upscaling
        // smears 1px strokes (`info.circle`, `magnifyingglass`, `gearshape`) across pixels.
        let fit = (box_side / max_dim).min(1.);
        let size = entry.size * fit;
        let origin = r.center() - entry.center * fit;
        let aligned = (origin * scale).round() / scale;
        let rect = Rect::from_min_size(
            r.center() + (aligned - r.center()) * draw_scale,
            size * draw_scale,
        );
        let mut mesh = Mesh::with_texture(tex_id);
        mesh.add_rect_with_uv(rect, uv, color);
        if angle_rad.abs() >= 0.001 {
            mesh.rotate(egui::emath::Rot2::from_angle(angle_rad), r.center());
        }
        p.add(Shape::mesh(mesh));
    }
}

#[derive(Clone, Default)]
struct Icons {
    recent: std::collections::VecDeque<((Id, u16, u16), TextureHandle)>,
    retired: Vec<TextureHandle>,
    pass: u64,
}

/// Drop all cached sizes of a path after its identity or native badge changes.
pub fn invalidate_file_icon(ctx: &Context, path: &Path) {
    let path_id = Id::new(path);
    ctx.data_mut(|d| {
        let icons = d.get_temp_mut_or_default::<Icons>(Id::new("native-file-icon-lru"));
        icons.recent.retain(|((id, _, _), handle)| {
            if *id == path_id {
                icons.retired.push(handle.clone());
                return false;
            }
            true
        });
    });
}

/// # Panics
/// Panics if the texture cache invariants fail.
///
/// Load and cache the native macOS application bundle icon for `path`.
#[must_use]
pub fn file_icon_texture(ctx: &Context, path: &Path, size_pt: f32) -> Option<TextureHandle> {
    let scale = ctx.pixels_per_point().max(1.);
    let key = (Id::new(path), (size_pt * 4.) as u16, (scale * 100.) as u16);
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
    fn navigation_symbols_use_existing_passes_without_restarting_idle_paint() {
        let ctx = Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let mut visits = Vec::new();
        for pass in 0..6 {
            let output = ctx.run(egui::RawInput::default(), |ctx| {
                prepare_navigation(
                    ctx,
                    [Icon::Grid, Icon::Folder].into_iter().inspect(|&which| {
                        visits.push(which);
                    }),
                    [("Disk", true), ("文件夹", false)].into_iter(),
                );
                if pass >= 3 {
                    crate::text::prepare_navigation_label(ctx, "Disk", true);
                    crate::text::prepare_navigation_label(ctx, "文件夹", false);
                    for which in [Icon::Grid, Icon::Folder] {
                        assert!(icon_bitmap(ctx, which, crate::tokens::ICON).is_some());
                    }
                }
            });
            match pass {
                1 => assert_eq!(visits.last(), Some(&Icon::Grid)),
                2 => assert_eq!(visits.last(), Some(&Icon::Folder)),
                _ => assert_eq!(visits.len(), 0),
            }
            visits.clear();
            if pass >= 3 {
                assert_eq!(output.textures_delta.set.len(), 0);
                assert_eq!(
                    output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
                    std::time::Duration::MAX
                );
            }
        }
    }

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
    fn final_rotation_frame_reuses_the_same_symbol_and_pixel_origin() {
        let ctx = Context::default();
        let look = crate::tokens::Look::default();
        crate::tokens::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
        let center = pos2(20.25, 18.75);
        let rect = Rect::from_center_size(center, vec2(16., 16.));
        for scale in [1., 1.5, 2.] {
            ctx.set_pixels_per_point(scale);
            for glyph in [Icon::ChevronRight, Icon::Copy, Icon::Check, Icon::Grid] {
                let draw = |angle| {
                    let output = ctx.run(egui::RawInput::default(), |ctx| {
                        let painter = ctx.layer_painter(egui::LayerId::background());
                        icon_transformed(&painter, rect, glyph, Color32::WHITE, 1., angle);
                    });
                    output
                        .shapes
                        .into_iter()
                        .find_map(|shape| match shape.shape {
                            Shape::Mesh(mesh) => Some(mesh),
                            _ => None,
                        })
                        .expect("symbol quad")
                };
                let moving = draw(0.0011);
                let idle = draw(0.);
                assert_eq!(moving.texture_id, idle.texture_id);
                for (a, b) in moving.vertices.iter().zip(&idle.vertices) {
                    assert_eq!(a.uv, b.uv);
                    assert!(a.pos.distance(b.pos) < 0.03, "{glyph:?} scale {scale}");
                }
            }
        }
    }

    #[test]
    fn sf_symbols_center_the_visible_ink_on_both_axes() {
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
            let (mut left, mut right) = (bmp.width_px, 0usize);
            let (mut wsum, mut ywsum) = (0.0_f64, 0.0_f64);
            for y in 0..bmp.height_px {
                let mut row_ink = 0.0_f64;
                let row = &bmp.alpha[y * bmp.width_px..(y + 1) * bmp.width_px];
                for (x, &a) in row.iter().enumerate() {
                    if a >= 24 {
                        left = left.min(x);
                        right = right.max(x + 1);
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
            let mid = f32::midpoint(left as f32, right as f32) / scale;
            assert!((bmp.ink_center_x_pt - mid).abs() < 1e-3, "{glyph:?}");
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
