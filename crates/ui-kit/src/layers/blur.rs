mod gpu;
mod pack;
mod pipelines;
mod resources;

pub(crate) use pack::pin_shape_textures;

use egui::{
    Color32, Context, Id, LayerId, Rect, Shape, TextureId, Ui,
    emath::TSTransform,
    epaint::{ClippedShape, Primitive, shape_transform},
    layers::ShapeIdx,
};
use egui_wgpu::{
    Callback, CallbackResources, CallbackTrait, RenderState, Renderer, ScreenDescriptor,
};
use gpu::{BlurFadeGpu, BlurJob, BoundTexture, CapturedMesh, PreparedComposite};
use rustc_hash::FxHashMap;
use std::sync::{Arc, Mutex, Weak};

const BLUR_RENDERER_KEY: &str = "folira-blur-renderer-handle";
const BLUR_ACTIVE_PASS_KEY: &str = "folira-blur-active-pass";
const BLUR_FALLBACK_MAP_KEY: &str = "folira-blur-fallback-map";
const BLUR_TESS_CACHE_KEY: &str = "folira-blur-tess-cache";
const MAX_TESS_CACHE_ENTRIES: usize = 8;

#[derive(Clone)]
struct RendererHandle(Arc<egui::mutex::RwLock<Renderer>>);

#[derive(Clone, Default)]
struct BlurFallbackMap {
    pass: u64,
    entries: FxHashMap<usize, (Arc<[ClippedShape]>, BlurSpec)>,
}

#[derive(Clone)]
struct TessellatedShapes {
    meshes: Arc<[CapturedMesh]>,
    bounds: Rect,
    needed_tex: Arc<[TextureId]>,
}

#[derive(Clone, Default)]
struct BlurTessCache {
    entries: Vec<(Weak<[ClippedShape]>, u32, TessellatedShapes)>,
}

/// Parameters for unified Apple-style GPU optical blur + opacity + transform compositing.
#[derive(Clone, Copy, Debug)]
pub struct BlurSpec {
    pub clip_rect: Rect,
    pub blur_radius: f32,
    pub opacity: f32,
    pub transform: TSTransform,
}

impl BlurSpec {
    #[must_use]
    pub const fn new(clip_rect: Rect, blur_radius: f32, opacity: f32) -> Self {
        Self {
            clip_rect,
            blur_radius,
            opacity,
            transform: TSTransform::IDENTITY,
        }
    }

    #[must_use]
    pub const fn with_transform(mut self, transform: TSTransform) -> Self {
        self.transform = transform;
        self
    }
}

/// Install the shared Metal GPU blur-fade pipeline once during `App::new`.
/// Safe to omit in headless unit tests (callers fall back automatically to pure egui shapes).
pub fn install_blur_renderer(ctx: &Context, render_state: &RenderState) {
    {
        let mut renderer = render_state.renderer.write();
        if renderer.callback_resources.get::<BlurFadeGpu>().is_none() {
            let gpu = BlurFadeGpu::new(&render_state.device, render_state.target_format);
            renderer.callback_resources.insert(gpu);
        }
    }
    ctx.data_mut(|d| {
        d.insert_temp(
            Id::new(BLUR_RENDERER_KEY),
            RendererHandle(render_state.renderer.clone()),
        );
    });
}

/// Reclaim offscreen GPU blur scratch textures automatically after sustained idle frames so
/// resting memory usage stays at 0 bytes when no fade-blur animations are running.
pub fn tick_blur_idle(ctx: &Context) {
    let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let active_pass = ctx.data(|d| d.get_temp::<u64>(Id::new(BLUR_ACTIVE_PASS_KEY)));
    if active_pass == Some(pass) || super::popover::popup_departing(ctx) {
        return;
    }
    ctx.data_mut(|d| d.remove::<BlurTessCache>(Id::new(BLUR_TESS_CACHE_KEY)));
    ctx.data_mut(|d| d.remove::<BlurFallbackMap>(Id::new(BLUR_FALLBACK_MAP_KEY)));
    let Some(handle) = ctx.data(|d| d.get_temp::<RendererHandle>(Id::new(BLUR_RENDERER_KEY)))
    else {
        return;
    };
    let reclaim = handle
        .0
        .write()
        .callback_resources
        .get_mut::<BlurFadeGpu>()
        .and_then(BlurFadeGpu::tick_idle);
    if let Some(delay) = reclaim {
        // An idle application may not otherwise draw another frame.
        ctx.request_repaint_after(delay);
    }
}

/// Expand any in-frame GPU blur callbacks back into plain egui shapes before storing a snapshot
/// for departing page/workspace ghosts. Guarantees ghost snapshots never capture live GPU
/// callbacks or stale `wgpu::Texture` handles across frames.
#[must_use]
pub fn resolve_captured_shapes(ctx: &Context, shapes: Vec<ClippedShape>) -> Arc<[ClippedShape]> {
    if !shapes.iter().any(|s| matches!(s.shape, Shape::Callback(_))) {
        return shapes.into();
    }
    let pass = ctx.cumulative_pass_nr();
    let map = ctx.data(|d| {
        d.get_temp::<BlurFallbackMap>(Id::new(BLUR_FALLBACK_MAP_KEY))
            .filter(|m| m.pass == pass)
    });
    let mut out = Vec::with_capacity(shapes.len());
    for item in shapes {
        if let Shape::Callback(cb) = &item.shape {
            let key = Arc::as_ptr(&cb.callback).cast::<()>() as usize;
            if let Some(m) = &map
                && let Some((orig, spec)) = m.entries.get(&key)
            {
                for raw in orig.iter() {
                    if let Some(flat) = flatten_shape(raw, *spec, item.clip_rect) {
                        out.push(flat);
                    }
                }
            }
        } else {
            out.push(item);
        }
    }
    out.into()
}

fn flatten_shape(
    original: &ClippedShape,
    spec: BlurSpec,
    outer_clip: Rect,
) -> Option<ClippedShape> {
    if matches!(original.shape, Shape::Callback(_) | Shape::Noop) {
        return None;
    }
    let mut shape = original.clone();
    if spec.transform != TSTransform::IDENTITY {
        shape.transform(spec.transform);
    }
    if spec.opacity < 0.999 {
        let opacity = spec.opacity;
        shape_transform::adjust_colors(&mut shape.shape, move |c| {
            if *c != Color32::PLACEHOLDER {
                *c = c.gamma_multiply(opacity);
            }
        });
    }
    shape.clip_rect = shape
        .clip_rect
        .intersect(spec.clip_rect)
        .intersect(outer_clip);
    shape.clip_rect.is_positive().then_some(shape)
}

fn record_blur_fallback(
    ctx: &Context,
    callback: &egui::PaintCallback,
    shapes: Arc<[ClippedShape]>,
    spec: BlurSpec,
) {
    let pass = ctx.cumulative_pass_nr();
    // An immediate settings viewport has its own pass counter, but shares
    // Metal resources with the parent responsible for idle reclamation.
    let root_pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    let cb_key = Arc::as_ptr(&callback.callback).cast::<()>() as usize;
    ctx.data_mut(|d| {
        d.insert_temp(Id::new(BLUR_ACTIVE_PASS_KEY), root_pass);
        let map = d.get_temp_mut_or_default::<BlurFallbackMap>(Id::new(BLUR_FALLBACK_MAP_KEY));
        if map.pass != pass {
            map.pass = pass;
            map.entries.clear();
        }
        map.entries.insert(cb_key, (shapes, spec));
    });
}

/// Composite shapes emitted into `layer` in `start..end` with unified GPU fade blur, opacity,
/// and transform — falling back cleanly to pure egui shape mutation when blur is inactive,
/// running headless, or on a texture's first birth frame.
pub fn blur_layer_range(
    ctx: &Context,
    layer: LayerId,
    start: ShapeIdx,
    end: ShapeIdx,
    spec: BlurSpec,
) {
    composite_range(ctx, layer, start, end, spec, || {
        let raw_shapes: Vec<ClippedShape> = ctx.graphics(|g| {
            g.get(layer).map_or_default(|list| {
                list.all_entries()
                    .skip(start.0)
                    .take(end.0 - start.0)
                    .cloned()
                    .collect()
            })
        });
        resolve_captured_shapes(ctx, raw_shapes)
    });
}

pub(super) fn composite_range(
    ctx: &Context,
    layer: LayerId,
    start: ShapeIdx,
    end: ShapeIdx,
    spec: BlurSpec,
    capture: impl FnOnce() -> Arc<[ClippedShape]>,
) {
    if start.0 >= end.0 {
        return;
    }
    if spec.blur_radius >= 0.15 && spec.opacity > 0.002 {
        let flat_shapes = capture();
        if let Some((_callback_rect, cb_clip, callback)) =
            build_callback(ctx, &flat_shapes, spec, false)
        {
            record_blur_fallback(ctx, &callback, flat_shapes, spec);
            ctx.graphics_mut(|g| {
                let list = g.entry(layer);
                list.set(start, cb_clip, Shape::Callback(callback));
                for i in (start.0 + 1)..end.0 {
                    list.reset_shape(ShapeIdx(i));
                }
            });
            return;
        }
    }
    apply_fallback_range(ctx, layer, start, end, spec);
}

/// Paint pre-captured static departing ghost `shapes` (e.g. page/workspace transitions) with
/// unified GPU fade blur, caching tessellation across fade frames via `Weak` identity so frozen
/// ghosts tessellate once instead of every 120 Hz frame.
pub(super) fn replay_cached(painter: &egui::Painter, shapes: &Arc<[ClippedShape]>, spec: BlurSpec) {
    if shapes.is_empty() || spec.opacity <= 0.002 {
        return;
    }
    let ctx = painter.ctx();
    if spec.blur_radius >= 0.15
        && let Some((_, cb_clip, callback)) = build_callback(ctx, shapes, spec, true)
    {
        record_blur_fallback(ctx, &callback, shapes.clone(), spec);
        painter
            .with_clip_rect(cb_clip)
            .add(Shape::Callback(callback));
        return;
    }
    replay_fallback_shapes(painter, shapes, spec);
}

/// Paint pre-captured departing ghost `shapes` with unified GPU fade blur, falling back cleanly
/// to normal egui replay when blur is inactive or headless.
pub fn blur_shapes(ui: &Ui, shapes: &[ClippedShape], spec: BlurSpec) {
    if shapes.is_empty() || spec.opacity <= 0.002 {
        return;
    }
    let ctx = ui.ctx();
    if spec.blur_radius >= 0.15 {
        let owned: Arc<[ClippedShape]> = shapes.to_vec().into();
        if let Some((_, cb_clip, callback)) = build_callback(ctx, &owned, spec, false) {
            record_blur_fallback(ctx, &callback, owned, spec);
            ui.painter()
                .with_clip_rect(cb_clip)
                .add(Shape::Callback(callback));
            return;
        }
    }
    replay_fallback_shapes(ui.painter(), shapes, spec);
}

fn shape_textures_live(shape: &Shape, mgr: &egui::epaint::TextureManager) -> bool {
    if let Shape::Vec(children) = shape {
        return children.iter().all(|c| shape_textures_live(c, mgr));
    }
    let tex_id = shape.texture_id();
    !matches!(tex_id, TextureId::Managed(id) if id != 0) || mgr.meta(tex_id).is_some()
}

fn replay_fallback_shapes(painter: &egui::Painter, shapes: &[ClippedShape], spec: BlurSpec) {
    let mgr = painter.ctx().tex_manager();
    let guard = mgr.read();
    for original in shapes {
        if !shape_textures_live(&original.shape, &guard) {
            continue;
        }
        if let Some(shape) = flatten_shape(original, spec, painter.clip_rect()) {
            painter.with_clip_rect(shape.clip_rect).add(shape.shape);
        }
    }
}

fn apply_fallback_range(
    ctx: &Context,
    layer: LayerId,
    start: ShapeIdx,
    end: ShapeIdx,
    spec: BlurSpec,
) {
    ctx.graphics_mut(|g| {
        let list = g.entry(layer);
        if spec.transform != TSTransform::IDENTITY {
            list.transform_range(start, end, spec.transform);
        }
        let need_clip = spec.clip_rect != Rect::EVERYTHING;
        let need_fade = spec.opacity < 0.999;
        if need_clip || need_fade {
            let opacity = spec.opacity;
            for i in start.0..end.0 {
                list.mutate_shape(ShapeIdx(i), |item| {
                    if need_clip {
                        item.clip_rect = item.clip_rect.intersect(spec.clip_rect);
                    }
                    if need_fade {
                        shape_transform::adjust_colors(&mut item.shape, move |c| {
                            if *c != Color32::PLACEHOLDER {
                                *c = c.gamma_multiply(opacity);
                            }
                        });
                    }
                });
            }
        }
    });
}

fn tessellate_shapes(
    ctx: &Context,
    shapes: &[ClippedShape],
    ppp: f32,
) -> Option<TessellatedShapes> {
    let primitives = ctx.tessellate(shapes.to_vec(), ppp);
    if primitives.is_empty()
        || primitives
            .iter()
            .any(|p| matches!(p.primitive, Primitive::Callback(_)))
    {
        return None;
    }
    let mut meshes = Vec::with_capacity(primitives.len());
    let mut bounds = Rect::NOTHING;
    let mut needed_tex = Vec::<TextureId>::new();
    for prim in primitives {
        let Primitive::Mesh(mesh) = prim.primitive else {
            continue;
        };
        if mesh.indices.is_empty() || !prim.clip_rect.is_positive() {
            continue;
        }
        let mesh_rect = mesh.calc_bounds().intersect(prim.clip_rect);
        if !mesh_rect.is_positive() {
            continue;
        }
        bounds = bounds.union(mesh_rect);
        if !needed_tex.contains(&mesh.texture_id) {
            needed_tex.push(mesh.texture_id);
        }
        meshes.push(CapturedMesh {
            clip_rect: prim.clip_rect,
            mesh,
        });
    }
    if meshes.is_empty() || !bounds.is_positive() {
        return None;
    }
    Some(TessellatedShapes {
        meshes: meshes.into(),
        bounds,
        needed_tex: needed_tex.into(),
    })
}

fn tessellate_or_cached(
    ctx: &Context,
    shapes: &Arc<[ClippedShape]>,
    ppp: f32,
    cacheable: bool,
) -> Option<TessellatedShapes> {
    if !cacheable {
        return tessellate_shapes(ctx, shapes, ppp);
    }
    let ppp_bits = ppp.to_bits();
    let weak = Arc::downgrade(shapes);
    let cache_id = Id::new(BLUR_TESS_CACHE_KEY);
    if let Some(hit) = ctx.data(|d| {
        d.get_temp::<BlurTessCache>(cache_id).and_then(|c| {
            c.entries
                .iter()
                .find(|(w, bits, _)| *bits == ppp_bits && w.ptr_eq(&weak))
                .map(|(_, _, t)| t.clone())
        })
    }) {
        return Some(hit);
    }
    let built = tessellate_shapes(ctx, shapes, ppp)?;
    ctx.data_mut(|d| {
        let cache = d.get_temp_mut_or_default::<BlurTessCache>(cache_id);
        cache.entries.retain(|(w, _, _)| w.strong_count() > 0);
        if cache.entries.len() >= MAX_TESS_CACHE_ENTRIES {
            cache.entries.remove(0);
        }
        cache.entries.push((weak, ppp_bits, built.clone()));
    });
    Some(built)
}

fn build_callback(
    ctx: &Context,
    shapes: &Arc<[ClippedShape]>,
    spec: BlurSpec,
    cacheable: bool,
) -> Option<(Rect, Rect, egui::PaintCallback)> {
    let handle = ctx.data(|d| d.get_temp::<RendererHandle>(Id::new(BLUR_RENDERER_KEY)))?;
    let ppp = ctx.pixels_per_point().max(1.0);
    let tess = tessellate_or_cached(ctx, shapes, ppp, cacheable)?;

    let mut textures = FxHashMap::default();
    let manager = ctx.tex_manager();
    let mut pinned = Vec::with_capacity(tess.needed_tex.len());
    {
        let mut guard = manager.write();
        let renderer = handle.0.read();
        // Validate every needed texture before retaining any handle so returning `None` never
        // drops a `TextureHandle` while the `TextureManager` write lock is held.
        for &tex_id in tess.needed_tex.iter() {
            let entry = renderer.texture(&tex_id)?;
            let gpu_tex = entry.texture.as_ref()?;
            if matches!(tex_id, TextureId::Managed(_)) {
                let meta = guard.meta(tex_id)?;
                if [gpu_tex.width() as usize, gpu_tex.height() as usize] != meta.size {
                    return None;
                }
            }
            textures.insert(
                tex_id,
                BoundTexture {
                    texture: gpu_tex.clone(),
                    options: entry.options.unwrap_or(egui::TextureOptions::LINEAR),
                },
            );
        }
        // Pin every managed texture until `BlurFadeCallback` drops after `Queue::submit`, so
        // atlas rotations, icon LRU evictions, or immediate auxiliary viewports cannot free and
        // `.destroy()` a referenced texture before this frame finishes submitting.
        for &tex_id in tess.needed_tex.iter() {
            if matches!(tex_id, TextureId::Managed(_)) {
                guard.retain(tex_id);
                pinned.push(egui::TextureHandle::new(manager.clone(), tex_id));
            }
        }
    }

    let screen = ctx.content_rect();
    // A departing snapshot keeps the same source grid while its blur radius
    // changes. The Gaussian and the final transform still run on every frame.
    let extent = if cacheable {
        spec.blur_radius
            .max(crate::tokens::look(ctx).motion.blur.radius)
    } else {
        spec.blur_radius
    };
    let pad_pt = (extent * 2.5).ceil().clamp(2.0, 72.0);
    // Align offscreen ROI to 4-px physical Retina multiples so full-, half-, and quarter-res
    // blur pyramid tiers divide cleanly with zero subpixel drift as blur settles to 0.
    let raw_roi = tess.bounds.expand(pad_pt);
    let min_px = (raw_roi.min * ppp).floor();
    let span_px = ((raw_roi.max * ppp).ceil() - min_px).max(egui::vec2(4.0, 4.0));
    let aligned_span = egui::vec2(
        (span_px.x / 4.0).ceil() * 4.0,
        (span_px.y / 4.0).ceil() * 4.0,
    );
    let max_px = min_px + aligned_span;
    let roi_pt = Rect::from_min_max(min_px / ppp, max_px / ppp);
    let screen_quad_pt = spec.transform.mul_rect(roi_pt);
    let cb_clip = spec.clip_rect.intersect(screen);
    let callback_rect = screen_quad_pt.intersect(cb_clip);
    if !callback_rect.is_positive() {
        return None;
    }

    let cb = BlurFadeCallback {
        roi_pt,
        screen_quad_pt,
        blur_pt: spec.blur_radius,
        opacity: spec.opacity.clamp(0.0, 1.0),
        meshes: tess.meshes,
        textures,
        _pinned: pinned,
        slot: Arc::new(Mutex::new(None)),
    };
    let paint_cb = Callback::new_paint_callback(callback_rect, cb);
    Some((callback_rect, cb_clip, paint_cb))
}

struct BlurFadeCallback {
    roi_pt: Rect,
    screen_quad_pt: Rect,
    blur_pt: f32,
    opacity: f32,
    meshes: Arc<[CapturedMesh]>,
    textures: FxHashMap<TextureId, BoundTexture>,
    _pinned: Vec<egui::TextureHandle>,
    slot: Arc<Mutex<Option<PreparedComposite>>>,
}

impl CallbackTrait for BlurFadeCallback {
    fn prepare(
        &self,
        device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        screen_descriptor: &ScreenDescriptor,
        egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        let Some(gpu) = callback_resources.get_mut::<BlurFadeGpu>() else {
            return Vec::new();
        };
        let ppp = screen_descriptor.pixels_per_point.max(1.0);
        let screen_size_pt = [
            screen_descriptor.size_in_pixels[0] as f32 / ppp,
            screen_descriptor.size_in_pixels[1] as f32 / ppp,
        ];
        let job = BlurJob {
            roi_pt: self.roi_pt,
            screen_quad_pt: self.screen_quad_pt,
            blur_pt: self.blur_pt,
            opacity: self.opacity,
            pixels_per_point: ppp,
            screen_size_pt,
            meshes: &self.meshes,
            textures: &self.textures,
        };
        let prepared = gpu.execute(device, queue, egui_encoder, &job);
        if let Ok(mut guard) = self.slot.lock() {
            *guard = prepared;
        }
        Vec::new()
    }

    fn finish_prepare(
        &self,
        _device: &egui_wgpu::wgpu::Device,
        queue: &egui_wgpu::wgpu::Queue,
        _egui_encoder: &mut egui_wgpu::wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<egui_wgpu::wgpu::CommandBuffer> {
        if let Some(gpu) = callback_resources.get_mut::<BlurFadeGpu>() {
            gpu.end_frame(queue);
        }
        Vec::new()
    }

    fn paint(
        &self,
        info: egui::PaintCallbackInfo,
        render_pass: &mut egui_wgpu::wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        let Some(gpu) = callback_resources.get::<BlurFadeGpu>() else {
            return;
        };
        let Some(prepared) = self.slot.lock().ok().and_then(|g| g.clone()) else {
            return;
        };
        let [sw, sh] = info.screen_size_px;
        let clip = info.clip_rect_in_pixels();
        let max_x = sw.cast_signed();
        let max_y = sh.cast_signed();
        let x0 = clip.left_px.clamp(0, max_x) as u32;
        let y0 = clip.top_px.clamp(0, max_y) as u32;
        let x1 = (clip.left_px + clip.width_px).clamp(x0.cast_signed(), max_x) as u32;
        let y1 = (clip.top_px + clip.height_px).clamp(y0.cast_signed(), max_y) as u32;
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        render_pass.set_viewport(0.0, 0.0, sw as f32, sh as f32, 0.0, 1.0);
        render_pass.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
        render_pass.set_pipeline(&gpu.composite_pipeline);
        render_pass.set_bind_group(0, &prepared.uniform_bg, &[prepared.uniform_offset]);
        render_pass.set_bind_group(1, &prepared.atlas_bg, &[]);
        render_pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        gpu::{BlurFadeGpu, BlurJob, BoundTexture, CapturedMesh},
        pack::gaussian_bilinear_taps,
    };
    use egui::{Color32, Pos2, Rect, TextureId, epaint::Mesh, pos2};
    use egui_wgpu::wgpu;
    use rustc_hash::FxHashMap;

    #[test]
    fn gaussian_bilinear_kernel_conserves_energy_and_is_monotone() {
        for sigma in [0.35_f32, 0.9, 1.8, 3.0, 5.5] {
            let (taps, count) = gaussian_bilinear_taps(sigma);
            assert!((1..=8).contains(&count), "sigma={sigma} count={count}");
            let sum = taps[0].1 + 2.0 * taps[1..count as usize].iter().map(|t| t.1).sum::<f32>();
            assert!(
                (sum - 1.0).abs() < 1e-4,
                "sigma={sigma}: weights sum to {sum}, expected 1.0"
            );
            for pair in taps[1..count as usize].windows(2) {
                assert!(pair[1].0 > pair[0].0, "offsets must strictly increase");
            }
        }
    }

    fn create_white_test_texture(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> FxHashMap<TextureId, BoundTexture> {
        let white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-white"),
            size: wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            white_tex.as_image_copy(),
            &[255u8; 4 * 4 * 4],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16),
                rows_per_image: Some(4),
            },
            wgpu::Extent3d {
                width: 4,
                height: 4,
                depth_or_array_layers: 1,
            },
        );
        let mut textures = FxHashMap::default();
        textures.insert(
            TextureId::Managed(0),
            BoundTexture {
                texture: white_tex,
                options: egui::TextureOptions::LINEAR,
            },
        );
        textures
    }

    struct MetalBlurHarness {
        device: wgpu::Device,
        queue: wgpu::Queue,
        gpu: BlurFadeGpu,
        out_tex: wgpu::Texture,
        readback: wgpu::Buffer,
        captured: std::sync::Arc<[CapturedMesh]>,
        textures: FxHashMap<TextureId, BoundTexture>,
    }

    fn create_metal_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .ok()?;
        Some(
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("Metal device"),
        )
    }

    impl MetalBlurHarness {
        fn new() -> Option<Self> {
            let (device, queue) = create_metal_device()?;
            let textures = create_white_test_texture(&device, &queue);
            let out_dim = 128u32;
            let out_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test-out"),
                size: wgpu::Extent3d {
                    width: out_dim,
                    height: out_dim,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let readback = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("test-readback"),
                size: u64::from(out_dim * out_dim * 4),
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut mesh = Mesh::default();
            mesh.add_colored_rect(
                Rect::from_min_max(pos2(48.0, 48.0), pos2(80.0, 80.0)),
                Color32::WHITE,
            );
            let captured = vec![CapturedMesh {
                clip_rect: Rect::from_min_max(Pos2::ZERO, pos2(128.0, 128.0)),
                mesh,
            }];
            let gpu = BlurFadeGpu::new(&device, wgpu::TextureFormat::Rgba8Unorm);
            Some(Self {
                device,
                queue,
                gpu,
                out_tex,
                readback,
                captured: captured.into(),
                textures,
            })
        }

        fn run(&mut self, blur_pt: f32) -> (u8, u8, f64) {
            let out_dim = self.out_tex.width();
            let out_view = self
                .out_tex
                .create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("test-blur-encoder"),
                });
            let roi = Rect::from_min_max(Pos2::ZERO, pos2(128.0, 128.0));
            let job = BlurJob {
                roi_pt: roi,
                screen_quad_pt: roi,
                blur_pt,
                opacity: 1.0,
                pixels_per_point: 1.0,
                screen_size_pt: [128.0, 128.0],
                meshes: &self.captured,
                textures: &self.textures,
            };
            let prepared = self
                .gpu
                .execute(&self.device, &self.queue, &mut encoder, &job)
                .expect("prepared composite");
            self.gpu.end_frame(&self.queue);
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("test-composite"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &out_view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                pass.set_pipeline(&self.gpu.composite_pipeline);
                pass.set_bind_group(0, &prepared.uniform_bg, &[prepared.uniform_offset]);
                pass.set_bind_group(1, &prepared.atlas_bg, &[]);
                pass.draw(0..6, 0..1);
            }
            encoder.copy_texture_to_buffer(
                self.out_tex.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &self.readback,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(out_dim * 4),
                        rows_per_image: Some(out_dim),
                    },
                },
                wgpu::Extent3d {
                    width: out_dim,
                    height: out_dim,
                    depth_or_array_layers: 1,
                },
            );
            self.queue.submit([encoder.finish()]);
            let slice = self.readback.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            rx.recv().expect("map signal").expect("map ok");
            let data = slice.get_mapped_range();
            let alpha_at = |x: u32, y: u32| data[((y * out_dim + x) * 4 + 3) as usize];
            let mut sum = 0.0_f64;
            for px in data.as_chunks::<4>().0 {
                sum += f64::from(px[3]) / 255.0;
            }
            let center = alpha_at(64, 64);
            let outside_halo = alpha_at(46, 64);
            drop(data);
            self.readback.unmap();
            (center, outside_halo, sum)
        }
    }

    #[test]
    fn metal_replay_switches_sources_and_survives_idle_reclamation() {
        let Some(mut harness) = MetalBlurHarness::new() else {
            return;
        };
        let reference = harness.run(2.);
        assert!(reference.0 > 200);
        assert!(harness.run(8.).1 > reference.1);
        let square = std::mem::take(&mut harness.captured);
        assert_eq!(harness.run(2.).0, 0);
        harness.captured = square;
        assert_eq!(harness.run(2.).0, reference.0);
        assert!(harness.gpu.tick_idle().is_some());
        assert!((0..32).any(|_| harness.gpu.tick_idle().is_none()));
        assert!(harness.gpu.tick_idle().is_none());
        assert_eq!(harness.run(2.).0, reference.0);
    }

    #[test]
    fn metal_blur_pipeline_spreads_gaussian_halo_and_conserves_alpha_across_all_tiers() {
        let Some(mut harness) = MetalBlurHarness::new() else {
            return;
        };

        // Exercise all 3 resolution tiers: full-res (2.0 pt), half-res (8.0 pt), quarter-res (20.0 pt).
        for blur_pt in [2.0_f32, 8.0, 20.0] {
            let (center, outside_halo, sum) = harness.run(blur_pt);
            assert!(
                center > 60,
                "blur_pt={blur_pt}: center alpha {center} too low"
            );
            assert!(
                outside_halo > 5,
                "blur_pt={blur_pt}: expected Gaussian halo outside square, got {outside_halo}"
            );
            assert!(
                (sum - 1024.0).abs() / 1024.0 < 0.05,
                "blur_pt={blur_pt}: alpha energy drifted ({sum} vs 1024)"
            );
        }
    }

    fn submit_egui_frame(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        renderer: &egui::mutex::RwLock<egui_wgpu::Renderer>,
        out_view: &wgpu::TextureView,
        output: &egui::FullOutput,
        prims: &[egui::ClippedPrimitive],
    ) {
        let desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [256, 256],
            pixels_per_point: 1.0,
        };
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let mut r = renderer.write();
        for (id, delta) in &output.textures_delta.set {
            r.update_texture(device, queue, *id, delta);
        }
        let extra = r.update_buffers(device, queue, &mut enc, prims, &desc);
        {
            let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("e2e-egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: out_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                        store: wgpu::StoreOp::Store,
                    },
                    depth_slice: None,
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            r.render(&mut pass.forget_lifetime(), prims, &desc);
        }
        for id in &output.textures_delta.free {
            r.free_texture(id);
        }
        queue.submit(extra.into_iter().chain(std::iter::once(enc.finish())));
    }

    struct E2eMetalRig {
        device: wgpu::Device,
        queue: wgpu::Queue,
        renderer: std::sync::Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
        ctx: egui::Context,
        out_view: wgpu::TextureView,
        screen: Rect,
    }

    impl E2eMetalRig {
        fn new() -> Option<Self> {
            let (device, queue) = create_metal_device()?;
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let renderer = std::sync::Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
                &device,
                format,
                egui_wgpu::RendererOptions::default(),
            )));
            renderer
                .write()
                .callback_resources
                .insert(BlurFadeGpu::new(&device, format));
            let ctx = egui::Context::default();
            ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(super::BLUR_RENDERER_KEY),
                    super::RendererHandle(renderer.clone()),
                );
            });
            let out_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("e2e-blur-out"),
                size: wgpu::Extent3d {
                    width: 256,
                    height: 256,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());
            Some(Self {
                device,
                queue,
                renderer,
                ctx,
                out_view,
                screen: Rect::from_min_max(Pos2::ZERO, pos2(256.0, 256.0)),
            })
        }

        fn run_frame(&self, frame_idx: u32, ui_fn: impl FnMut(&egui::Context)) -> bool {
            let output = self.ctx.run(
                egui::RawInput {
                    screen_rect: Some(self.screen),
                    time: Some(f64::from(frame_idx) * 0.016),
                    ..egui::RawInput::default()
                },
                ui_fn,
            );
            let prims = self
                .ctx
                .tessellate(output.shapes.clone(), output.pixels_per_point);
            let has_cb = prims
                .iter()
                .any(|p| matches!(p.primitive, egui::epaint::Primitive::Callback(_)));
            submit_egui_frame(
                &self.device,
                &self.queue,
                &self.renderer,
                &self.out_view,
                &output,
                &prims,
            );
            has_cb
        }
    }

    #[test]
    fn egui_context_blur_layer_range_and_shapes_execute_without_deadlock() {
        let Some(rig) = E2eMetalRig::new() else {
            return;
        };
        let screen = rig.screen;
        // Frame 0 uploads egui's managed texture; frame 1 exercises live GPU blur for both
        // `blur_layer_range` and `blur_shapes`; frame 2 exercises idle ticking.
        let mut saw_callback = false;
        for frame_idx in 0..3u32 {
            let has_cb = rig.run_frame(frame_idx, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let layer = ui.layer_id();
                    let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                    ui.painter().rect_filled(
                        Rect::from_min_max(pos2(32.0, 32.0), pos2(128.0, 96.0)),
                        8.0,
                        Color32::WHITE,
                    );
                    let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                    if frame_idx == 1 {
                        super::blur_layer_range(
                            ctx,
                            layer,
                            start,
                            end,
                            super::BlurSpec::new(screen, 8.0, 0.5),
                        );
                        let ghost = egui::epaint::ClippedShape {
                            clip_rect: screen,
                            shape: egui::Shape::rect_filled(
                                Rect::from_min_max(pos2(140.0, 40.0), pos2(220.0, 120.0)),
                                6.0,
                                Color32::LIGHT_BLUE,
                            ),
                        };
                        super::blur_shapes(ui, &[ghost], super::BlurSpec::new(screen, 6.0, 0.6));
                    }
                });
                super::tick_blur_idle(ctx);
            });
            if frame_idx == 1 {
                saw_callback = has_cb;
            }
        }
        assert!(
            saw_callback,
            "expected live Metal PaintCallback on frame 1 after texture upload"
        );
    }

    #[test]
    fn rapid_nested_blur_and_ghost_replay_never_captures_stale_callbacks_or_hangs_metal() {
        let Some(rig) = E2eMetalRig::new() else {
            return;
        };
        let screen = rig.screen;
        let mut ghosts: Vec<std::sync::Arc<[egui::epaint::ClippedShape]>> = Vec::new();
        for frame_idx in 0..16u32 {
            rig.run_frame(frame_idx, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    for g in &ghosts {
                        super::blur_shapes(ui, g, super::BlurSpec::new(screen, 10.0, 0.45));
                    }
                    let mut next_ghosts = Vec::new();
                    for tile in 0..3u32 {
                        let layer = ui.layer_id();
                        let start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                        let x = 12.0 + (tile as f32) * 76.0;
                        ui.painter().rect_filled(
                            Rect::from_min_max(pos2(x, 20.0), pos2(x + 68.0, 220.0)),
                            6.0,
                            Color32::WHITE,
                        );
                        // Nested inner blur inside the tile (reproduces rapid-switch trigger).
                        let inner_start = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                        ui.painter().rect_filled(
                            Rect::from_min_max(pos2(x + 8.0, 28.0), pos2(x + 56.0, 48.0)),
                            4.0,
                            Color32::LIGHT_BLUE,
                        );
                        let inner_end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                        super::blur_layer_range(
                            ctx,
                            layer,
                            inner_start,
                            inner_end,
                            super::BlurSpec::new(screen, 6.0, 0.6),
                        );
                        let end = ctx.graphics_mut(|g| g.entry(layer).next_idx());
                        let raw: Vec<_> = ctx.graphics(|g| {
                            g.get(layer).map_or_default(|l| {
                                l.all_entries().skip(start.0).cloned().collect()
                            })
                        });
                        let captured = super::resolve_captured_shapes(ctx, raw);
                        assert!(
                            !captured
                                .iter()
                                .any(|s| matches!(s.shape, egui::Shape::Callback(_))),
                            "captured ghost must never retain Shape::Callback"
                        );
                        next_ghosts.push(captured);
                        super::blur_layer_range(
                            ctx,
                            layer,
                            start,
                            end,
                            super::BlurSpec::new(screen, 8.0 + (tile as f32) * 4.0, 0.5),
                        );
                    }
                    ghosts = next_ghosts;
                });
            });
        }
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    struct RetinaMetalRig {
        device: wgpu::Device,
        queue: wgpu::Queue,
        renderer: std::sync::Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
        ctx: egui::Context,
        out_tex: wgpu::Texture,
        out_view: wgpu::TextureView,
        readback: Option<(wgpu::Buffer, u32)>,
        view_size: [f32; 2],
        pixel_size: [u32; 2],
        ppp: f32,
    }

    impl RetinaMetalRig {
        fn new(view_w: f32, view_h: f32, ppp: f32, with_readback: bool) -> Option<Self> {
            let (device, queue) = create_metal_device()?;
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let renderer = std::sync::Arc::new(egui::mutex::RwLock::new(egui_wgpu::Renderer::new(
                &device,
                format,
                egui_wgpu::RendererOptions::default(),
            )));
            renderer
                .write()
                .callback_resources
                .insert(BlurFadeGpu::new(&device, format));
            let ctx = egui::Context::default();
            let look = crate::tokens::Look::default();
            crate::theme::apply(&ctx, look, crate::tokens::Palette::new(false, look.accent));
            ctx.data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(super::BLUR_RENDERER_KEY),
                    super::RendererHandle(renderer.clone()),
                );
            });
            let (pix_w, pix_h) = ((view_w * ppp) as u32, (view_h * ppp) as u32);
            let usage = if with_readback {
                wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC
            } else {
                wgpu::TextureUsages::RENDER_ATTACHMENT
            };
            let out_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("retina-metal-out"),
                size: wgpu::Extent3d {
                    width: pix_w,
                    height: pix_h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            });
            let out_view = out_tex.create_view(&wgpu::TextureViewDescriptor::default());
            let readback = with_readback.then(|| {
                let bytes_per_row = (pix_w * 4).div_ceil(256) * 256;
                let buf = device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("retina-metal-readback"),
                    size: u64::from(bytes_per_row * pix_h),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                (buf, bytes_per_row)
            });
            Some(Self {
                device,
                queue,
                renderer,
                ctx,
                out_tex,
                out_view,
                readback,
                view_size: [view_w, view_h],
                pixel_size: [pix_w, pix_h],
                ppp,
            })
        }

        fn run(&self, time: f64, ui_fn: impl FnMut(&egui::Context)) -> usize {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.view_size.into())),
                time: Some(time),
                ..egui::RawInput::default()
            };
            input
                .viewports
                .entry(egui::ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(self.ppp);
            let output = self.ctx.run(input, ui_fn);
            let prims = self.ctx.tessellate(output.shapes.clone(), self.ppp);
            let cb_count = prims
                .iter()
                .filter(|p| matches!(p.primitive, egui::epaint::Primitive::Callback(_)))
                .count();
            let desc = egui_wgpu::ScreenDescriptor {
                size_in_pixels: self.pixel_size,
                pixels_per_point: self.ppp,
            };
            let mut enc = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
            {
                let mut r = self.renderer.write();
                for (id, delta) in &output.textures_delta.set {
                    r.update_texture(&self.device, &self.queue, *id, delta);
                }
                let extra = r.update_buffers(&self.device, &self.queue, &mut enc, &prims, &desc);
                {
                    let pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("retina-metal-pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &self.out_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                store: wgpu::StoreOp::Store,
                            },
                            depth_slice: None,
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    });
                    r.render(&mut pass.forget_lifetime(), &prims, &desc);
                }
                if let Some((buf, bytes_per_row)) = &self.readback {
                    enc.copy_texture_to_buffer(
                        self.out_tex.as_image_copy(),
                        wgpu::TexelCopyBufferInfo {
                            buffer: buf,
                            layout: wgpu::TexelCopyBufferLayout {
                                offset: 0,
                                bytes_per_row: Some(*bytes_per_row),
                                rows_per_image: Some(self.pixel_size[1]),
                            },
                        },
                        wgpu::Extent3d {
                            width: self.pixel_size[0],
                            height: self.pixel_size[1],
                            depth_or_array_layers: 1,
                        },
                    );
                }
                self.queue
                    .submit(extra.into_iter().chain(std::iter::once(enc.finish())));
                // Match `egui_wgpu::winit::Painter`: free retired textures strictly AFTER submit.
                for id in &output.textures_delta.free {
                    r.free_texture(id);
                }
            }
            cb_count
        }

        fn opaque_x_span(&self) -> Option<(u32, u32)> {
            let (buf, bytes_per_row) = self.readback.as_ref()?;
            let slice = buf.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            rx.recv().expect("map").expect("ok");
            let data = slice.get_mapped_range();
            let [pix_w, pix_h] = self.pixel_size;
            let mut min_x = u32::MAX;
            let mut max_x = 0u32;
            for y in 0..pix_h {
                let row =
                    &data[(y * bytes_per_row) as usize..((y * bytes_per_row) + pix_w * 4) as usize];
                for x in 0..pix_w {
                    if row[(x * 4 + 3) as usize] > 128 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            drop(data);
            buf.unmap();
            (min_x <= max_x).then_some((min_x, max_x))
        }

        fn pixel_rgba(&self, x: u32, y: u32) -> Option<[u8; 4]> {
            let (buf, bytes_per_row) = self.readback.as_ref()?;
            let slice = buf.slice(..);
            let (tx, rx) = std::sync::mpsc::channel();
            slice.map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
            let _ = self.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            });
            rx.recv().expect("map").expect("ok");
            let data = slice.get_mapped_range();
            let off = (y * bytes_per_row + x * 4) as usize;
            let px = [data[off], data[off + 1], data[off + 2], data[off + 3]];
            drop(data);
            buf.unmap();
            Some(px)
        }
    }

    #[test]
    fn retina_offcenter_page_switch_has_zero_x_drift_and_workspace_switch_blurs_on_metal() {
        let Some(rig) = RetinaMetalRig::new(760.0, 540.0, 2.0, true) else {
            return;
        };
        let stage = Rect::from_min_max(pos2(195.0, 88.0), pos2(749.0, 529.0));
        let run_page = |t: f64, page: usize| -> (usize, Option<(u32, u32)>) {
            let cbs = rig.run(t, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        crate::components::animated_page_switch(
                            ui,
                            egui::Id::new("retina-prefs-body"),
                            page,
                            crate::components::PageAxis::Vertical,
                            stage,
                            |ui| {
                                let color = if page == 0 {
                                    Color32::from_rgb(255, 0, 0)
                                } else {
                                    Color32::from_rgb(0, 255, 0)
                                };
                                ui.painter().rect_filled(
                                    Rect::from_min_size(
                                        pos2(220.0, 180.0),
                                        egui::vec2(120.0, 80.0),
                                    ),
                                    0.0,
                                    color,
                                );
                            },
                        );
                    });
            });
            (cbs, rig.opaque_x_span())
        };

        let (_, base0) = run_page(1.0, 0);
        let (_, base1) = run_page(1.02, 0);
        assert_eq!(base0, base1);
        let (base_min, base_max) = base1.expect("settled page 0 pixels");
        assert_eq!((base_min, base_max), (440, 679));

        let mut saw_blur_cbs = 0usize;
        for step in 0..10u32 {
            let (cbs, span) = run_page(1.04 + f64::from(step) * 0.02, 1);
            saw_blur_cbs += cbs;
            if let Some((min_x, max_x)) = span {
                let center = f64::from(min_x + max_x) * 0.5;
                let base_center = f64::from(base_min + base_max) * 0.5;
                assert!(
                    (center - base_center).abs() <= 2.0,
                    "step={step}: center drifted {center} vs {base_center} (span={min_x}..{max_x})"
                );
            }
        }
        assert!(
            saw_blur_cbs >= 4,
            "expected live Metal blur callbacks during page switch"
        );
    }

    #[test]
    fn workspace_switch_emits_live_metal_blur_for_departing_and_arriving_tiles() {
        let Some(rig) = RetinaMetalRig::new(1280.0, 800.0, 2.0, false) else {
            return;
        };
        let mut tiles = crate::tiles::Tiles::new([
            (
                crate::tiles::Node::split(
                    crate::tiles::Axis::Across,
                    0.65,
                    crate::tiles::Node::tile(1u8),
                    crate::tiles::Node::tile(2u8),
                ),
                1u8,
            ),
            (
                crate::tiles::Node::split(
                    crate::tiles::Axis::Across,
                    0.6,
                    crate::tiles::Node::split(
                        crate::tiles::Axis::Down,
                        0.5,
                        crate::tiles::Node::tile(3u8),
                        crate::tiles::Node::tile(4u8),
                    ),
                    crate::tiles::Node::tile(5u8),
                ),
                3u8,
            ),
        ]);
        let labels = crate::tiles::Labels {
            application: "Folira",
            maximize: "Max",
            restore: "Restore",
            detach: "Detach",
            dock: "Dock",
            close: "Close",
            empty: "Empty",
        };
        let run_ws = |t: f64, tiles: &mut crate::tiles::Tiles<u8>| -> usize {
            rig.run(t, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        let _ = tiles.show(
                            ui,
                            labels,
                            |p| {
                                let name = ["Search", "Inspector", "Tree", "Treemap", "Events"]
                                    [(p - 1) as usize];
                                (name, crate::components::Icon::Search)
                            },
                            |_| crate::tokens::TilePadding::Panel,
                            |_, ui| {
                                ui.painter().rect_filled(
                                    Rect::from_min_size(ui.min_rect().min, egui::vec2(220., 120.)),
                                    8.0,
                                    Color32::from_rgb(80, 140, 240),
                                );
                            },
                        );
                    });
            })
        };

        let _ = run_ws(1.0, &mut tiles);
        let _ = run_ws(1.02, &mut tiles);
        tiles.switch(1);
        let mut peak_cbs = 0usize;
        for step in 0..14u32 {
            peak_cbs = peak_cbs.max(run_ws(1.04 + f64::from(step) * 0.02, &mut tiles));
        }
        // All departing tiles of Workspace 0 merge into a single unified Metal blur ghost while
        // the 3 arriving tiles fade in crisp (exactly 1 live Metal blur callback at peak).
        assert_eq!(
            peak_cbs, 1,
            "expected exactly 1 merged departing workspace Metal blur pass (arriving tiles stay crisp), got {peak_cbs}"
        );
        assert_eq!(run_ws(3.0, &mut tiles), 0);
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    fn textured_icon_mesh(tex_id: TextureId, side: f32) -> egui::Mesh {
        let mut mesh = egui::Mesh::with_texture(tex_id);
        mesh.add_rect_with_uv(
            Rect::from_min_size(Pos2::new(40.0, 40.0), egui::vec2(side, side)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        mesh
    }

    #[test]
    fn blur_fade_pins_departing_ghost_managed_textures() {
        let Some(rig) = RetinaMetalRig::new(640.0, 480.0, 2.0, false) else {
            return;
        };
        let stage = Rect::from_min_size(Pos2::new(20.0, 20.0), egui::vec2(320.0, 260.0));
        let mut icon_a = Some(rig.ctx.load_texture(
            "inspector-hero-a",
            egui::ColorImage::filled([64, 64], Color32::from_rgb(90, 170, 250)),
            egui::TextureOptions::LINEAR,
        ));
        let icon_a_id = icon_a.as_ref().expect("tex").id();
        let icon_b = rig.ctx.load_texture(
            "inspector-hero-b",
            egui::ColorImage::filled([64, 64], Color32::from_rgb(240, 120, 90)),
            egui::TextureOptions::LINEAR,
        );
        let fade_id = egui::Id::new("insp-pin");

        for t in [1.0, 1.02] {
            let _ = rig.run(t, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    crate::components::animated_content_fade(ui, fade_id, 1, stage, |ui| {
                        ui.painter()
                            .add(egui::Shape::mesh(textured_icon_mesh(icon_a_id, 48.0)));
                    });
                });
            });
        }

        // Click another Treemap block (state 1 -> 2), dropping caller's `icon_a` handle right as
        // `PageGhost` starts blurring out. `PageGhost` + `BlurFadeCallback` must keep `icon_a_id`
        // pinned across `free_texture` and `Queue::submit` with zero validation errors.
        drop(icon_a.take());
        let mut saw_blur = 0usize;
        for step in 0..10u32 {
            saw_blur += rig.run(1.04 + f64::from(step) * 0.02, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    crate::components::animated_content_fade(ui, fade_id, 2, stage, |ui| {
                        ui.painter()
                            .add(egui::Shape::mesh(textured_icon_mesh(icon_b.id(), 48.0)));
                    });
                });
            });
        }
        assert!(
            saw_blur >= 3,
            "expected live Metal blur passes for pinned departing Inspector icon, got {saw_blur}"
        );

        let _ = rig.run(3.0, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::components::animated_content_fade(ui, fade_id, 2, stage, |ui| {
                    ui.painter()
                        .add(egui::Shape::mesh(textured_icon_mesh(icon_b.id(), 48.0)));
                });
            });
        });
        assert!(
            rig.ctx.tex_manager().read().meta(icon_a_id).is_none(),
            "departed ghost texture should release once fade finishes"
        );
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    #[test]
    fn blur_fade_survives_mid_pass_eviction_and_rejects_freed_textures() {
        let Some(rig) = RetinaMetalRig::new(640.0, 480.0, 2.0, false) else {
            return;
        };
        let stage = Rect::from_min_size(Pos2::new(20.0, 20.0), egui::vec2(320.0, 260.0));

        // Mid-pass race: a live texture is captured by `blur_shapes`, THEN evicted later in the
        // same pass, AND an auxiliary immediate viewport drains `textures_delta.free` + calls
        // `renderer.free_texture` BEFORE the root viewport submits. `BlurFadeCallback._pinned`
        // must prevent premature `.destroy()` so `Queue::submit` succeeds cleanly on Metal.
        let mut raced = Some(rig.ctx.load_texture(
            "raced-icon",
            egui::ColorImage::filled([32, 32], Color32::from_rgb(120, 220, 140)),
            egui::TextureOptions::LINEAR,
        ));
        let raced_id = raced.as_ref().expect("tex").id();
        let _ = rig.run(1.0, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.painter()
                    .add(egui::Shape::mesh(textured_icon_mesh(raced_id, 32.0)));
            });
        });
        let raced_shapes = [egui::epaint::ClippedShape {
            clip_rect: stage,
            shape: egui::Shape::mesh(textured_icon_mesh(raced_id, 32.0)),
        }];
        let renderer_handle = rig.renderer.clone();
        let raced_cbs = rig.run(1.02, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::blur_shapes(ui, &raced_shapes, super::BlurSpec::new(stage, 8.0, 0.5));
            });
            drop(raced.take());
            let aux_delta = ctx.tex_manager().write().take_delta();
            let mut r = renderer_handle.write();
            for free_id in &aux_delta.free {
                r.free_texture(free_id);
            }
        });
        assert_eq!(
            raced_cbs, 1,
            "pinned BlurFadeCallback must survive mid-pass eviction + auxiliary viewport free_texture"
        );
        assert!(
            rig.ctx.tex_manager().read().meta(raced_id).is_none(),
            "raced texture must unpin and release once BlurFadeCallback drops after submit"
        );

        // Unpinned texture freed earlier in the SAME pass (before `renderer.free_texture` runs)
        // must be rejected cleanly instead of producing a callback referencing a destroyed texture.
        let temp = rig.ctx.load_texture(
            "ephemeral-tex",
            egui::ColorImage::filled([32, 32], Color32::WHITE),
            egui::TextureOptions::LINEAR,
        );
        let temp_id = temp.id();
        let _ = rig.run(1.04, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.painter()
                    .add(egui::Shape::mesh(textured_icon_mesh(temp_id, 32.0)));
            });
        });
        let expired_shapes = [egui::epaint::ClippedShape {
            clip_rect: stage,
            shape: egui::Shape::mesh(textured_icon_mesh(temp_id, 32.0)),
        }];
        drop(temp);
        let expired_cbs = rig.run(1.06, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                super::blur_shapes(ui, &expired_shapes, super::BlurSpec::new(stage, 8.0, 0.5));
            });
        });
        assert_eq!(
            expired_cbs, 0,
            "freed texture must never produce a BlurFadeCallback referencing a destroyed texture"
        );
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    #[test]
    fn content_fade_diff_keeps_static_pixels_unblurred_on_metal() {
        let Some(rig) = RetinaMetalRig::new(400.0, 320.0, 2.0, true) else {
            return;
        };
        let stage = Rect::from_min_size(Pos2::ZERO, egui::vec2(400.0, 320.0));
        let static_bar = Rect::from_min_size(pos2(40.0, 40.0), egui::vec2(120.0, 32.0));
        let dynamic_bar = Rect::from_min_size(pos2(40.0, 160.0), egui::vec2(120.0, 32.0));

        let run = |t: f64, key: u64, dyn_col: Color32| {
            rig.run(t, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        crate::components::animated_content_fade(
                            ui,
                            egui::Id::new("metal-diff-fade"),
                            key,
                            stage,
                            |ui| {
                                ui.painter().rect_filled(
                                    static_bar,
                                    0.0,
                                    Color32::from_rgb(255, 0, 0),
                                );
                                ui.painter().rect_filled(dynamic_bar, 0.0, dyn_col);
                            },
                        );
                    });
            })
        };

        let _ = run(1.0, 1, Color32::from_rgb(0, 0, 255));
        let _ = run(1.02, 1, Color32::from_rgb(0, 0, 255));

        let mut blur_cbs = 0usize;
        for step in 0..8u32 {
            blur_cbs += run(
                1.04 + f64::from(step) * 0.02,
                2,
                Color32::from_rgb(0, 255, 0),
            );
            // Static red bar at y=40..72pt (80..144px at 2x Retina) must stay razor-sharp
            // solid red with zero ghost drift or blur halo above y=40pt (74px).
            let inside = rig.pixel_rgba(200, 112).expect("inside static bar");
            assert_eq!(
                inside,
                [255, 0, 0, 255],
                "step={step}: static red bar must remain full-opacity unblurred red, got {inside:?}"
            );
            let above = rig.pixel_rgba(200, 74).expect("above static bar");
            assert_eq!(
                above[3], 0,
                "step={step}: static bar must not emit blurred ghost halo above its top edge, got {above:?}"
            );
        }
        assert!(
            blur_cbs >= 3,
            "changing bar must still emit live Metal blur callbacks, got {blur_cbs}"
        );
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    #[test]
    fn content_fade_char_diff_keeps_static_prefix_pixels_identical_on_metal() {
        let Some(rig) = RetinaMetalRig::new(480.0, 160.0, 2.0, true) else {
            return;
        };
        let stage = Rect::from_min_size(Pos2::ZERO, egui::vec2(480.0, 160.0));
        let line_rect = Rect::from_min_size(pos2(24.0, 56.0), egui::vec2(420.0, 24.0));

        let run = |t: f64, key: u64, label: &str| {
            rig.run(t, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        crate::components::animated_content_fade(
                            ui,
                            egui::Id::new("metal-char-diff-fade"),
                            key,
                            stage,
                            |ui| {
                                crate::text::paint_line(
                                    ui.painter(),
                                    line_rect,
                                    egui::Align::Min,
                                    label,
                                    crate::tokens::TextRole::Mono,
                                    false,
                                    Color32::WHITE,
                                );
                            },
                        );
                    });
            })
        };

        let _ = run(1.0, 1, "/System/Library/postfix/trace");
        let _ = run(1.02, 1, "/System/Library/postfix/trace");
        // Snapshot pixels covering the unchanged prefix `/System/Library/` (x = 48..260 px, y = 96..172 px).
        let mut prefix_baseline = Vec::new();
        let mut prefix_ink = 0usize;
        for py in 96..172u32 {
            for px in 48..260u32 {
                let rgba = rig.pixel_rgba(px, py).expect("baseline prefix pixel");
                if rgba[3] > 200 {
                    prefix_ink += 1;
                }
                prefix_baseline.push((px, py, rgba));
            }
        }
        assert!(
            prefix_ink > 200,
            "expected real rasterized prefix glyphs, got {prefix_ink}"
        );

        let mut blur_cbs = 0usize;
        for step in 0..8u32 {
            blur_cbs += run(
                1.04 + f64::from(step) * 0.02,
                2,
                "/System/Library/postfix/saved",
            );
            for &(px, py, expected) in &prefix_baseline {
                let actual = rig.pixel_rgba(px, py).expect("transition prefix pixel");
                assert_eq!(
                    actual, expected,
                    "step={step}: static prefix pixel ({px},{py}) drifted/blurred during suffix transition: got {actual:?}, expected {expected:?}"
                );
            }
        }
        assert!(
            blur_cbs >= 3,
            "changed suffix must emit live Metal blur callbacks, got {blur_cbs}"
        );
        let _ = rig.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }
}
