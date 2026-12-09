use egui::{Pos2, Rect};

/// Hardware-bilinear-paired 1D Gaussian kernel: `([(offset_texels, weight); 8], tap_count)`.
pub(super) type GaussianKernel = ([(f32, f32); 8], u32);

/// Compute hardware-bilinear-paired 1D Gaussian weights (`[(offset_texels, weight); 8]`, `count`).
/// Pair-combining adjacent discrete taps cuts GPU texture bandwidth in half with exact math.
pub(super) fn gaussian_bilinear_taps(sigma: f32) -> GaussianKernel {
    let sigma = sigma.clamp(0.2, 6.0);
    let inv_two_s2 = 0.5 / (sigma * sigma);
    let mut g = [0.0_f32; 15];
    g[0] = 1.0;
    for (k, slot) in g.iter_mut().enumerate().skip(1) {
        let kf = k as f32;
        *slot = (-(kf * kf) * inv_two_s2).exp();
    }
    let mut taps = [(0.0_f32, 0.0_f32); 8];
    taps[0] = (0.0, g[0]);
    let mut total = g[0];
    let mut count = 1u32;
    for pair in 0..7usize {
        let k1 = 2 * pair + 1;
        let k2 = k1 + 1;
        let w = g[k1] + g[k2];
        if w < 5e-4 {
            break;
        }
        let off = k1 as f32 + g[k2] / w;
        taps[count as usize] = (off, w);
        total += 2.0 * w;
        count += 1;
    }
    let inv_total = 1.0 / total.max(1e-6);
    for t in &mut taps[..count as usize] {
        t.1 *= inv_total;
    }
    (taps, count)
}

pub(super) fn local_scissor(
    clip: Rect,
    roi_origin: Pos2,
    ppp: f32,
    max_w: u32,
    max_h: u32,
) -> [u32; 4] {
    let x0 = ((clip.min.x - roi_origin.x) * ppp)
        .floor()
        .clamp(0.0, max_w as f32) as u32;
    let y0 = ((clip.min.y - roi_origin.y) * ppp)
        .floor()
        .clamp(0.0, max_h as f32) as u32;
    let x1 = ((clip.max.x - roi_origin.x) * ppp)
        .ceil()
        .clamp(x0 as f32, max_w as f32) as u32;
    let y1 = ((clip.max.y - roi_origin.y) * ppp)
        .ceil()
        .clamp(y0 as f32, max_h as f32) as u32;
    [x0, y0, x1 - x0, y1 - y0]
}

fn push_f32(buf: &mut [u8], offset: usize, v: f32) {
    buf[offset..offset + 4].copy_from_slice(&v.to_ne_bytes());
}

fn push_u32(buf: &mut [u8], offset: usize, v: u32) {
    buf[offset..offset + 4].copy_from_slice(&v.to_ne_bytes());
}

pub(super) fn pack_raster_uniforms(origin_pt: [f32; 2], size_pt: [f32; 2]) -> [u8; 16] {
    let mut out = [0u8; 16];
    push_f32(&mut out, 0, origin_pt[0]);
    push_f32(&mut out, 4, origin_pt[1]);
    push_f32(&mut out, 8, size_pt[0]);
    push_f32(&mut out, 12, size_pt[1]);
    out
}

pub(super) fn pack_downsample_uniforms(tex_size: [u32; 2], roi: [u32; 2]) -> [u8; 176] {
    let mut out = [0u8; 176];
    let tw = tex_size[0] as f32;
    let th = tex_size[1] as f32;
    let rw = roi[0] as f32 / tw;
    let rh = roi[1] as f32 / th;
    let hx = 0.5 / tw;
    let hy = 0.5 / th;
    push_f32(&mut out, 8, rw);
    push_f32(&mut out, 12, rh);
    push_f32(&mut out, 16, hx);
    push_f32(&mut out, 20, hy);
    push_f32(&mut out, 24, (rw - hx).max(hx));
    push_f32(&mut out, 28, (rh - hy).max(hy));
    push_f32(&mut out, 32, hx);
    push_f32(&mut out, 36, hy);
    out
}

pub(super) fn pack_blur_uniforms(
    tex_size: [u32; 2],
    roi: [u32; 2],
    dir: [f32; 2],
    kernel: &GaussianKernel,
) -> [u8; 176] {
    let mut out = [0u8; 176];
    let tw = tex_size[0] as f32;
    let th = tex_size[1] as f32;
    let rw = roi[0] as f32 / tw;
    let rh = roi[1] as f32 / th;
    let hx = 0.5 / tw;
    let hy = 0.5 / th;
    push_f32(&mut out, 8, rw);
    push_f32(&mut out, 12, rh);
    push_f32(&mut out, 16, hx);
    push_f32(&mut out, 20, hy);
    push_f32(&mut out, 24, (rw - hx).max(hx));
    push_f32(&mut out, 28, (rh - hy).max(hy));
    push_f32(&mut out, 32, dir[0] / tw);
    push_f32(&mut out, 36, dir[1] / th);
    push_u32(&mut out, 40, kernel.1);
    for (i, &(off, w)) in kernel.0.iter().enumerate() {
        let base = 48 + i * 16;
        push_f32(&mut out, base, off);
        push_f32(&mut out, base + 4, w);
    }
    out
}

pub(super) fn pack_composite_uniforms(
    quad: Rect,
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    screen_size_pt: [f32; 2],
    opacity: f32,
    is_srgb: bool,
) -> [u8; 48] {
    let mut out = [0u8; 48];
    push_f32(&mut out, 0, quad.min.x);
    push_f32(&mut out, 4, quad.min.y);
    push_f32(&mut out, 8, quad.max.x);
    push_f32(&mut out, 12, quad.max.y);
    push_f32(&mut out, 16, uv_min[0]);
    push_f32(&mut out, 20, uv_min[1]);
    push_f32(&mut out, 24, uv_max[0]);
    push_f32(&mut out, 28, uv_max[1]);
    push_f32(&mut out, 32, screen_size_pt[0]);
    push_f32(&mut out, 36, screen_size_pt[1]);
    push_f32(&mut out, 40, opacity);
    push_u32(&mut out, 44, u32::from(is_srgb));
    out
}

fn collect_managed_textures(shape: &egui::Shape, out: &mut Vec<egui::TextureId>) {
    if let egui::Shape::Vec(children) = shape {
        for child in children {
            collect_managed_textures(child, out);
        }
        return;
    }
    let tex_id = shape.texture_id();
    if matches!(tex_id, egui::TextureId::Managed(id) if id != 0) && !out.contains(&tex_id) {
        out.push(tex_id);
    }
}

/// Retain [`egui::TextureHandle`]s for every live managed GPU texture referenced by `shapes`
/// (CoreText glyph atlases, native file/app icons, SF Symbols, brand artwork) so frozen ghost
/// snapshots and retained panels can never outlive their backing GPU textures.
#[must_use]
pub(crate) fn pin_shape_textures(
    ctx: &egui::Context,
    shapes: &[egui::epaint::ClippedShape],
) -> std::sync::Arc<[egui::TextureHandle]> {
    let mut used = Vec::new();
    for item in shapes {
        collect_managed_textures(&item.shape, &mut used);
    }
    if used.is_empty() {
        return std::sync::Arc::from([]);
    }
    let tex_mngr = ctx.tex_manager();
    let mut kept = Vec::with_capacity(used.len());
    {
        let mut mgr = tex_mngr.write();
        for tex_id in used {
            if mgr.meta(tex_id).is_some() {
                mgr.retain(tex_id);
                kept.push(egui::TextureHandle::new(tex_mngr.clone(), tex_id));
            }
        }
    }
    kept.into()
}
