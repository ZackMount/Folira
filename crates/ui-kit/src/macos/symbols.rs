//! Native macOS SF Symbols and `AppKit` application icon rasterization.
use objc2::AnyThread;
use objc2_app_kit::{
    NSBitmapImageRep, NSCalibratedRGBColorSpace, NSCompositingOperation, NSFontWeightMedium,
    NSGraphicsContext, NSImage, NSImageSymbolConfiguration, NSImageSymbolScale, NSWorkspace,
};
use objc2_foundation::{NSData, NSPoint, NSRect, NSSize, NSString};
use std::path::Path;

pub struct AlphaBitmap {
    pub width_px: usize,
    pub height_px: usize,
    pub width_pt: f32,
    pub height_pt: f32,
    /// Visual ink width of non-transparent symbol pixels, in points.
    pub ink_width_pt: f32,
    /// Visual ink height of non-transparent symbol pixels, in points.
    pub ink_height_pt: f32,
    /// Bottom edge of non-transparent symbol ink, measured downward from bitmap top in points.
    pub ink_bottom_from_top_pt: f32,
    /// Midpoint of visible coverage, excluding asymmetric SF Symbol side bearings.
    pub ink_center_x_pt: f32,
    /// Optical vertical midpoint of non-transparent symbol ink, measured downward from bitmap top in points.
    pub ink_center_y_pt: f32,
    pub alpha: Vec<u8>,
}

pub struct RgbaBitmap {
    pub width_px: usize,
    pub height_px: usize,
    pub rgba: Vec<u8>,
}

fn draw_image_rgba(
    image: &NSImage,
    width_pt: f32,
    height_pt: f32,
    scale: f32,
) -> Option<RgbaBitmap> {
    let actual_scale = scale.max(1.);
    let w_px = (width_pt * actual_scale).ceil().max(1.) as usize;
    let h_px = (height_pt * actual_scale).ceil().max(1.) as usize;
    let canvas_width = w_px as f32 / actual_scale;
    let canvas_height = h_px as f32 / actual_scale;
    let row_bytes = w_px.checked_mul(4)?;
    let mut pixels = vec![0u8; row_bytes.checked_mul(h_px)?];
    let mut plane: *mut u8 = pixels.as_mut_ptr();

    // SAFETY: `plane` points to a valid mutable buffer of `row_bytes * h_px` bytes
    // owned by `pixels` for the entire lifetime of `rep` inside this function.
    // `NSCalibratedRGBColorSpace` is an immutable AppKit constant with process lifetime.
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            &raw mut plane,
            w_px.cast_signed(),
            h_px.cast_signed(),
            8,
            4,
            true,
            false,
            NSCalibratedRGBColorSpace,
            row_bytes.cast_signed(),
            32,
        )
    }?;
    // Match `rep`'s logical size to exact integer pixels / scale so AppKit never introduces
    // fractional horizontal or vertical resampling blur on 1px SF Symbol strokes.
    rep.setSize(NSSize::new(
        f64::from(canvas_width),
        f64::from(canvas_height),
    ));

    let gfx = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&gfx));
    let dst = NSRect::new(
        NSPoint::new(
            f64::from((canvas_width - width_pt) * 0.5),
            f64::from((canvas_height - height_pt) * 0.5),
        ),
        NSSize::new(f64::from(width_pt), f64::from(height_pt)),
    );
    let src = NSRect::new(NSPoint::new(0., 0.), NSSize::new(0., 0.));
    image.drawInRect_fromRect_operation_fraction(dst, src, NSCompositingOperation::SourceOver, 1.0);
    gfx.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    drop(gfx);
    drop(rep);

    Some(RgbaBitmap {
        width_px: w_px,
        height_px: h_px,
        rgba: pixels,
    })
}

/// Rasterize an Apple SF Symbol into an 8-bit coverage mask at exact display scale.
#[must_use]
pub fn rasterize_sf_symbol(name: &str, point_size: f32, scale: f32) -> Option<AlphaBitmap> {
    let cf_name = NSString::from_str(name);
    let base = NSImage::imageWithSystemSymbolName_accessibilityDescription(&cf_name, None)?;
    // SAFETY: `NSFontWeightMedium` is an immutable AppKit font-weight constant.
    let weight = unsafe { NSFontWeightMedium };
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight_scale(
        f64::from(point_size),
        weight,
        NSImageSymbolScale::Medium,
    );
    let configured = base.imageWithSymbolConfiguration(&cfg).unwrap_or(base);
    let size = configured.size();
    let width_pt = (size.width as f32).max(1.);
    let height_pt = (size.height as f32).max(1.);
    let actual_scale = scale.max(1.);
    let rgba = draw_image_rgba(&configured, width_pt, height_pt, actual_scale)?;
    let alpha: Vec<u8> = rgba
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| px[3])
        .collect();
    let (mut min_x, mut max_x) = (rgba.width_px, 0usize);
    let (mut min_y, mut max_y) = (rgba.height_px, 0usize);
    let (mut wsum, mut ywsum) = (0.0_f64, 0.0_f64);
    for y in 0..rgba.height_px {
        let row = &alpha[y * rgba.width_px..(y + 1) * rgba.width_px];
        let mut row_ink = 0.0_f64;
        for (x, &a) in row.iter().enumerate() {
            if a >= 24 {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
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
    let (ink_width_pt, ink_height_pt, ink_bottom_from_top_pt, ink_center) =
        if min_y <= max_y && min_x <= max_x {
            let bbox_mid = f32::midpoint(min_y as f32, (max_y + 1) as f32) / actual_scale;
            let centroid = if wsum > 0.0 {
                (ywsum / wsum) as f32 / actual_scale
            } else {
                bbox_mid
            };
            // Blend geometric ink bounds with alpha center-of-mass so top-tabbed / bottom-heavy
            // symbols (`folder`, `internaldrive`) never visually sink below adjacent text baselines.
            (
                (max_x + 1 - min_x) as f32 / actual_scale,
                (max_y + 1 - min_y) as f32 / actual_scale,
                (max_y + 1) as f32 / actual_scale,
                [
                    f32::midpoint(min_x as f32, (max_x + 1) as f32) / actual_scale,
                    f32::midpoint(bbox_mid, centroid),
                ],
            )
        } else {
            (
                width_pt,
                height_pt,
                height_pt,
                [width_pt * 0.5, height_pt * 0.5],
            )
        };
    let bitmap_width_pt = rgba.width_px as f32 / actual_scale;
    let bitmap_height_pt = rgba.height_px as f32 / actual_scale;
    Some(AlphaBitmap {
        width_px: rgba.width_px,
        height_px: rgba.height_px,
        width_pt: bitmap_width_pt,
        height_pt: bitmap_height_pt,
        ink_width_pt,
        ink_height_pt,
        ink_bottom_from_top_pt,
        ink_center_x_pt: ink_center[0],
        ink_center_y_pt: ink_center[1],
        alpha,
    })
}

/// Rasterize the native macOS application bundle icon for `path` at `size_pt * scale`.
#[must_use]
pub fn rasterize_file_icon(path: &Path, size_pt: f32, scale: f32) -> Option<RgbaBitmap> {
    let ws = NSWorkspace::sharedWorkspace();
    let ns_path = NSString::from_str(&path.to_string_lossy());
    let image = ws.iconForFile(&ns_path);
    draw_image_rgba(&image, size_pt, size_pt, scale.max(1.))
}

/// Rasterize an embedded PNG/ICNS image byte slice via `NSImage` at exact display scale.
#[must_use]
pub fn rasterize_image_bytes(bytes: &[u8], size_pt: f32, scale: f32) -> Option<RgbaBitmap> {
    let data = NSData::with_bytes(bytes);
    let image = NSImage::initWithData(NSImage::alloc(), &data)?;
    draw_image_rgba(&image, size_pt, size_pt, scale.max(1.))
}

/// Convert embedded PNG/ICNS bytes into unpremultiplied `egui::IconData` for `ViewportBuilder::with_icon`.
#[must_use]
pub fn icon_data_from_bytes(bytes: &[u8], size_px: u32) -> Option<egui::IconData> {
    let mut bmp = rasterize_image_bytes(bytes, size_px as f32, 1.)?;
    for px in bmp.rgba.as_chunks_mut::<4>().0 {
        let a = u16::from(px[3]);
        if a > 0 && a < 255 {
            px[0] = ((u16::from(px[0]) * 255 + a / 2) / a).min(255) as u8;
            px[1] = ((u16::from(px[1]) * 255 + a / 2) / a).min(255) as u8;
            px[2] = ((u16::from(px[2]) * 255 + a / 2) / a).min(255) as u8;
        }
    }
    Some(egui::IconData {
        rgba: bmp.rgba,
        width: bmp.width_px as u32,
        height: bmp.height_px as u32,
    })
}

/// Returns `true` when the running executable resides inside a packaged macOS `.app` bundle
/// (`.../Name.app/Contents/MacOS/<binary>`).
#[must_use]
pub fn is_app_bundle() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let Some(macos_dir) = exe.parent() else {
        return false;
    };
    let Some(contents_dir) = macos_dir.parent() else {
        return false;
    };
    let Some(bundle_dir) = contents_dir.parent() else {
        return false;
    };
    macos_dir.file_name().is_some_and(|n| n == "MacOS")
        && contents_dir.file_name().is_some_and(|n| n == "Contents")
        && bundle_dir.extension().is_some_and(|ext| ext == "app")
}

/// Set or restore the macOS Dock and App Switcher icon.
///
/// Inside a packaged `.app` bundle, passes `None` to `setApplicationIconImage` so macOS renders
/// the bundle's native `CFBundleIconFile` (`.icns`) with full squircle and Liquid Glass fidelity
/// matching Finder. Outside a bundle (`cargo run`), applies `bytes` directly.
pub fn set_dock_icon_bytes(bytes: &[u8]) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    if is_app_bundle() {
        // SAFETY: Passing `None` resets `applicationIconImage` to the bundle's `CFBundleIconFile`.
        unsafe { app.setApplicationIconImage(None) };
        return;
    }
    let data = NSData::with_bytes(bytes);
    if let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) {
        // SAFETY: `image` is a valid retained `NSImage` passed on the AppKit main thread.
        unsafe { app.setApplicationIconImage(Some(&image)) };
    }
}
