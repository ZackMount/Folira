use super::{
    pack::{gaussian_bilinear_taps, local_scissor, pack_composite_uniforms, pack_raster_uniforms},
    pipelines::{
        create_layouts, create_quad_pipeline, create_raster_pipeline, create_sampler,
        premultiplied_blend,
    },
    resources::{
        FrameRingSlot, MAX_ATLAS_DIM, PassCtx, RasterTarget, RenderTarget, SCRATCH_FORMAT,
        SeparableSpec, ShelfAtlas, ensure_target, run_downsample, run_separable_into_atlas,
    },
};
use egui::{Rect, TextureId, epaint::Mesh};
use egui_wgpu::wgpu;
use rustc_hash::FxHashMap;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

const IDLE_RECLAIM_FRAMES: u32 = 30;
const IDLE_RECLAIM_SECS: Duration = Duration::from_millis(1500);
const FRAME_RING: usize = 6;

/// GPU-ready handle captured by [`BlurFadeGpu::execute`] for [`egui_wgpu::CallbackTrait::paint`].
#[derive(Clone)]
pub(super) struct PreparedComposite {
    pub(super) atlas_bg: wgpu::BindGroup,
    pub(super) uniform_bg: wgpu::BindGroup,
    pub(super) uniform_offset: u32,
}

/// One mesh draw inside an offscreen blur capture.
pub(super) struct CapturedMesh {
    pub(super) clip_rect: Rect,
    pub(super) mesh: Mesh,
}

/// Texture snapshot resolved on the UI thread right before `update_buffers` locks the renderer.
#[derive(Clone)]
pub(super) struct BoundTexture {
    pub(super) texture: wgpu::Texture,
    pub(super) options: egui::TextureOptions,
}

/// Complete job payload submitted by [`super::BlurFadeCallback`] to [`BlurFadeGpu`].
pub(super) struct BlurJob<'a> {
    pub(super) roi_pt: Rect,
    pub(super) screen_quad_pt: Rect,
    pub(super) blur_pt: f32,
    pub(super) opacity: f32,
    pub(super) pixels_per_point: f32,
    pub(super) screen_size_pt: [f32; 2],
    pub(super) meshes: &'a Arc<[CapturedMesh]>,
    pub(super) textures: &'a FxHashMap<TextureId, BoundTexture>,
}

struct CachedTexBinding {
    texture: wgpu::Texture,
    options: egui::TextureOptions,
    bind_group: wgpu::BindGroup,
}

/// Shared Metal GPU blur-fade renderer stored inside `egui_wgpu::CallbackResources`.
pub(super) struct BlurFadeGpu {
    uniform_bgl: wgpu::BindGroupLayout,
    texture_bgl: wgpu::BindGroupLayout,
    raster_pipeline: wgpu::RenderPipeline,
    downsample_pipeline: wgpu::RenderPipeline,
    blur_pipeline: wgpu::RenderPipeline,
    pub(super) composite_pipeline: wgpu::RenderPipeline,
    linear_sampler: wgpu::Sampler,
    nearest_sampler: wgpu::Sampler,
    target_is_srgb: bool,
    ring: [FrameRingSlot; FRAME_RING],
    ring_idx: usize,
    in_frame: bool,
    sources: [RasterTarget; 2],
    source: usize,
    ping_a: Option<RenderTarget>,
    half_a: Option<RenderTarget>,
    half_b: Option<RenderTarget>,
    quarter_a: Option<RenderTarget>,
    quarter_b: Option<RenderTarget>,
    atlas: ShelfAtlas,
    tex_cache: FxHashMap<TextureId, CachedTexBinding>,
    vert_scratch: Vec<u8>,
    idx_scratch: Vec<u8>,
    idle_frames: u32,
    last_active: Option<Instant>,
}

impl BlurFadeGpu {
    pub(super) fn new(device: &wgpu::Device, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("folira-blur-fade-shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("../blur_fade.wgsl").into()),
        });
        let (uniform_bgl, texture_bgl, layout) = create_layouts(device);
        let egui_blend = premultiplied_blend();
        let raster_pipeline = create_raster_pipeline(device, &layout, &shader, egui_blend);
        let downsample_pipeline = create_quad_pipeline(
            device,
            &layout,
            &shader,
            ("folira-blur-downsample", "vs_quad", "fs_downsample"),
            SCRATCH_FORMAT,
            None,
        );
        let blur_pipeline = create_quad_pipeline(
            device,
            &layout,
            &shader,
            ("folira-blur-separable", "vs_quad", "fs_blur"),
            SCRATCH_FORMAT,
            None,
        );
        let composite_pipeline = create_quad_pipeline(
            device,
            &layout,
            &shader,
            ("folira-blur-composite", "vs_composite", "fs_composite"),
            target_format,
            Some(egui_blend),
        );
        let ring = std::array::from_fn(|_| FrameRingSlot::new(device, &uniform_bgl));
        Self {
            ring,
            ring_idx: 0,
            in_frame: false,
            linear_sampler: create_sampler(device, wgpu::FilterMode::Linear),
            nearest_sampler: create_sampler(device, wgpu::FilterMode::Nearest),
            uniform_bgl,
            texture_bgl,
            raster_pipeline,
            downsample_pipeline,
            blur_pipeline,
            composite_pipeline,
            target_is_srgb: target_format.is_srgb(),
            sources: Default::default(),
            source: 0,
            ping_a: None,
            half_a: None,
            half_b: None,
            quarter_a: None,
            quarter_b: None,
            atlas: ShelfAtlas::new(),
            tex_cache: FxHashMap::default(),
            vert_scratch: Vec::new(),
            idx_scratch: Vec::new(),
            idle_frames: 0,
            last_active: None,
        }
    }

    pub(super) fn tick_idle(&mut self) -> Option<Duration> {
        let active = self.last_active?;
        self.in_frame = false;
        self.idle_frames = self.idle_frames.saturating_add(1);
        let remaining = IDLE_RECLAIM_SECS.saturating_sub(active.elapsed());
        if self.idle_frames >= IDLE_RECLAIM_FRAMES || remaining.is_zero() {
            self.sources = Default::default();
            self.ping_a = None;
            self.half_a = None;
            self.half_b = None;
            self.quarter_a = None;
            self.quarter_b = None;
            self.atlas.clear_all();
            self.tex_cache.clear();
            self.vert_scratch = Vec::new();
            self.idx_scratch = Vec::new();
            self.idle_frames = 0;
            self.last_active = None;
            return None;
        }
        Some(remaining)
    }

    /// Advance the upload ring strictly once per `Renderer::update_buffers` cycle.
    /// Subsequent callbacks in the same frame share the active slot and never reset offsets mid-frame.
    fn begin_frame(&mut self) {
        self.idle_frames = 0;
        self.last_active = Some(Instant::now());
        if !self.in_frame {
            self.in_frame = true;
            self.ring_idx = (self.ring_idx + 1) % FRAME_RING;
            self.ring[self.ring_idx].reset();
            self.atlas.reset_frame();
        }
    }

    /// Called from [`egui_wgpu::CallbackTrait::finish_prepare`] after all callbacks in the frame
    /// have recorded their passes: flushes all batched uniform/vertex/index data in at most 3
    /// `queue.write_buffer` calls total and unlocks the ring for the next frame.
    pub(super) fn end_frame(&mut self, queue: &wgpu::Queue) {
        if self.in_frame {
            self.ring[self.ring_idx].flush(queue);
            self.in_frame = false;
        }
    }

    fn bind_source_texture(
        &mut self,
        device: &wgpu::Device,
        id: TextureId,
        bound: &BoundTexture,
    ) -> wgpu::BindGroup {
        if let Some(hit) = self.tex_cache.get(&id)
            && hit.texture == bound.texture
            && hit.options == bound.options
        {
            return hit.bind_group.clone();
        }
        let view = bound
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let sampler = if bound.options.magnification == egui::TextureFilter::Nearest {
            &self.nearest_sampler
        } else {
            &self.linear_sampler
        };
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("folira-blur-src-tex"),
            layout: &self.texture_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        self.tex_cache.insert(
            id,
            CachedTexBinding {
                texture: bound.texture.clone(),
                options: bound.options,
                bind_group: bg.clone(),
            },
        );
        bg
    }

    pub(super) fn execute(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &BlurJob<'_>,
    ) -> Option<PreparedComposite> {
        self.begin_frame();
        let base_ppp = job.pixels_per_point.max(1.0);
        let raw_w = (job.roi_pt.width() * base_ppp).ceil().max(1.0);
        let raw_h = (job.roi_pt.height() * base_ppp).ceil().max(1.0);
        let max_side = (MAX_ATLAS_DIM - 2) as f32;
        // Scale down proportionally on ultra-wide 5K tiles so offscreen rasterization always covers
        // the exact `job.roi_pt` extent with zero cropping or horizontal stretch.
        let fit_scale = (max_side / raw_w.max(raw_h)).min(1.0);
        let full_ppp = base_ppp * fit_scale;
        let full_w = ((job.roi_pt.width() * full_ppp).round() as u32).clamp(1, MAX_ATLAS_DIM - 2);
        let full_h = ((job.roi_pt.height() * full_ppp).round() as u32).clamp(1, MAX_ATLAS_DIM - 2);
        let sigma_full = (job.blur_pt * full_ppp * 0.75).max(0.25);

        // Step large Retina panels (> 1M px) down to half-res earlier to cut fill-rate and VRAM 4x.
        let full_px = u64::from(full_w) * u64::from(full_h);
        let full_res_limit = if full_px > 1_000_000 { 1.2 } else { 2.2 };
        // On Retina displays, rasterizing large panels directly at half-res once blur enters the
        // half/quarter pyramid tiers cuts `src_target` VRAM and fragment shading 4x and eliminates
        // a full-Retina downsample render pass with mathematically indistinguishable Gaussian output.
        let large = full_px > 262_144;
        let direct_half = base_ppp >= 1.5 && large && sigma_full > full_res_limit;
        let (eff_ppp, roi_w, roi_h) = if direct_half {
            (
                full_ppp * 0.5,
                full_w.div_ceil(2).max(1),
                full_h.div_ceil(2).max(1),
            )
        } else {
            (full_ppp, full_w, full_h)
        };

        // A small header and a large page are typically composited together.
        // Separate the two sizes so they don't evict each other every frame.
        self.source = usize::from(large);
        if self.sources[self.source].prepare(
            device,
            (&self.texture_bgl, &self.linear_sampler),
            (roi_w, roi_h),
            job,
            eff_ppp,
        ) {
            self.rasterize_offscreen(device, queue, encoder, job, [roi_w, roi_h], eff_ppp);
        }

        // Pass 2: adaptive multi-scale quadrature-matched separable Gaussian into `result_atlas`.
        let (page_idx, out_w, out_h, slot_x, slot_y) = if direct_half {
            let sigma_half = (sigma_full * 0.5).max(0.25);
            if sigma_full <= 10.0 {
                self.run_full_res_blur(device, queue, encoder, roi_w, roi_h, sigma_half)?
            } else {
                self.run_half_res_blur(device, queue, encoder, roi_w, roi_h, sigma_half)?
            }
        } else if sigma_full <= full_res_limit {
            self.run_full_res_blur(device, queue, encoder, roi_w, roi_h, sigma_full)?
        } else if sigma_full <= 10.0 {
            self.run_half_res_blur(device, queue, encoder, roi_w, roi_h, sigma_full)?
        } else {
            self.run_quarter_res_blur(device, queue, encoder, roi_w, roi_h, sigma_full)?
        };

        let atlas = self.atlas.page(page_idx)?;
        // Each shelf slot has a 1px transparent gutter on all 4 sides, so mapping the exact
        // `[slot_x..slot_x+out_w]` UV extent aligns 1:1 with the sharp framebuffer pixels.
        let uv_min = [
            slot_x as f32 / atlas.width as f32,
            slot_y as f32 / atlas.height as f32,
        ];
        let uv_max = [
            (slot_x + out_w) as f32 / atlas.width as f32,
            (slot_y + out_h) as f32 / atlas.height as f32,
        ];
        let comp_bytes = pack_composite_uniforms(
            job.screen_quad_pt,
            uv_min,
            uv_max,
            job.screen_size_pt,
            job.opacity,
            self.target_is_srgb,
        );
        let (uniform_bg, uniform_offset) =
            self.ring[self.ring_idx]
                .uniforms
                .write(device, queue, &self.uniform_bgl, &comp_bytes);
        Some(PreparedComposite {
            atlas_bg: atlas.bind_group.clone(),
            uniform_bg,
            uniform_offset,
        })
    }

    fn rasterize_offscreen(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        job: &BlurJob<'_>,
        [roi_w, roi_h]: [u32; 2],
        eff_ppp: f32,
    ) {
        let mut vert_bytes = std::mem::take(&mut self.vert_scratch);
        let mut idx_bytes = std::mem::take(&mut self.idx_scratch);
        vert_bytes.clear();
        idx_bytes.clear();
        let mut draws: Vec<(u32, u32, i32, [u32; 4], wgpu::BindGroup)> =
            Vec::with_capacity(job.meshes.len());
        let roi_origin = job.roi_pt.min;
        let roi_size_pt = [job.roi_pt.width().max(1e-4), job.roi_pt.height().max(1e-4)];
        if self.tex_cache.len() > 32 {
            self.tex_cache.retain(|id, _| job.textures.contains_key(id));
        }

        for item in job.meshes.iter() {
            let Some(bound) = job.textures.get(&item.mesh.texture_id) else {
                continue;
            };
            let sc = local_scissor(item.clip_rect, roi_origin, eff_ppp, roi_w, roi_h);
            if sc[2] == 0 || sc[3] == 0 || item.mesh.indices.is_empty() {
                continue;
            }
            // epaint's Pod vertex layout is exactly the Metal raster
            // pipeline's float2/float2/rgba8. Let draw_indexed rebase the
            // indices instead of repacking every vertex on each blur pass.
            let base_v = i32::try_from(vert_bytes.len() / size_of::<egui::epaint::Vertex>())
                .expect("vertex buffer exceeds Metal limits");
            let first_i = (idx_bytes.len() / 4) as u32;
            vert_bytes.extend_from_slice(bytemuck::cast_slice(&item.mesh.vertices));
            idx_bytes.extend_from_slice(bytemuck::cast_slice(&item.mesh.indices));
            let tex_bg = self.bind_source_texture(device, item.mesh.texture_id, bound);
            draws.push((first_i, item.mesh.indices.len() as u32, base_v, sc, tex_bg));
        }

        let raster_bytes = pack_raster_uniforms([roi_origin.x, roi_origin.y], roi_size_pt);
        let slot = &mut self.ring[self.ring_idx];
        let (u_bg, u_off) = slot
            .uniforms
            .write(device, queue, &self.uniform_bgl, &raster_bytes);
        let uploaded = (!draws.is_empty()).then(|| {
            (
                slot.vertices.push(device, queue, &vert_bytes),
                slot.indices.push(device, queue, &idx_bytes),
            )
        });
        self.vert_scratch = vert_bytes;
        self.idx_scratch = idx_bytes;
        let Some(src) = &self.sources[self.source].target else {
            return;
        };
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("folira-blur-raster-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &src.view,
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
        if let Some(((vb, v_off, v_len), (ib, i_off, i_len))) = uploaded {
            pass.set_pipeline(&self.raster_pipeline);
            pass.set_viewport(0.0, 0.0, roi_w as f32, roi_h as f32, 0.0, 1.0);
            pass.set_bind_group(0, &u_bg, &[u_off]);
            pass.set_vertex_buffer(0, vb.slice(v_off..v_off + v_len));
            pass.set_index_buffer(ib.slice(i_off..i_off + i_len), wgpu::IndexFormat::Uint32);
            for (first_i, count, base_v, sc, tex_bg) in &draws {
                pass.set_scissor_rect(sc[0], sc[1], sc[2], sc[3]);
                pass.set_bind_group(1, tex_bg, &[]);
                pass.draw_indexed(*first_i..(*first_i + *count), *base_v, 0..1);
            }
        }
    }

    fn run_full_res_blur(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        sigma: f32,
    ) -> Option<(usize, u32, u32, u32, u32)> {
        let bind = (&self.texture_bgl, &self.linear_sampler);
        ensure_target(&mut self.ping_a, device, bind, (w, h), "folira-blur-ping-a");
        let (page_idx, slot_x, slot_y, must_clear) =
            self.atlas.alloc(device, bind.0, bind.1, w, h)?;
        let kernel = gaussian_bilinear_taps(sigma);
        let (src, ping, atlas) = (
            self.sources[self.source].target.as_ref()?,
            self.ping_a.as_ref()?,
            self.atlas.page(page_idx)?,
        );
        let mut pctx = PassCtx {
            device,
            queue,
            encoder,
            bgl: &self.uniform_bgl,
            uniforms: &mut self.ring[self.ring_idx].uniforms,
        };
        run_separable_into_atlas(
            &self.blur_pipeline,
            &mut pctx,
            (src, ping, atlas),
            SeparableSpec {
                dim: [w, h],
                slot: (slot_x, slot_y, must_clear),
                kernel: &kernel,
            },
        );
        Some((page_idx, w, h, slot_x, slot_y))
    }

    fn run_half_res_blur(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        sigma_full: f32,
    ) -> Option<(usize, u32, u32, u32, u32)> {
        let (hw, hh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
        let b = (&self.texture_bgl, &self.linear_sampler);
        ensure_target(&mut self.half_a, device, b, (hw, hh), "folira-blur-half-a");
        ensure_target(&mut self.half_b, device, b, (hw, hh), "folira-blur-half-b");
        let (page_idx, slot_x, slot_y, must_clear) = self.atlas.alloc(device, b.0, b.1, hw, hh)?;
        let (src, half_a, half_b, atlas) = (
            self.sources[self.source].target.as_ref()?,
            self.half_a.as_ref()?,
            self.half_b.as_ref()?,
            self.atlas.page(page_idx)?,
        );
        let mut pctx = PassCtx {
            device,
            queue,
            encoder,
            bgl: &self.uniform_bgl,
            uniforms: &mut self.ring[self.ring_idx].uniforms,
        };
        run_downsample(
            &self.downsample_pipeline,
            &mut pctx,
            (src, half_a),
            ([w, h], [hw, hh]),
        );
        // Quadrature variance match: 2x downsample adds ~0.125 half-px^2 variance.
        let sigma_half = ((sigma_full * 0.5).powi(2) - 0.125).max(0.16).sqrt();
        let kernel = gaussian_bilinear_taps(sigma_half);
        run_separable_into_atlas(
            &self.blur_pipeline,
            &mut pctx,
            (half_a, half_b, atlas),
            SeparableSpec {
                dim: [hw, hh],
                slot: (slot_x, slot_y, must_clear),
                kernel: &kernel,
            },
        );
        Some((page_idx, hw, hh, slot_x, slot_y))
    }

    fn run_quarter_res_blur(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        w: u32,
        h: u32,
        sigma_full: f32,
    ) -> Option<(usize, u32, u32, u32, u32)> {
        let (hw, hh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
        let (qw, qh) = (hw.div_ceil(2).max(1), hh.div_ceil(2).max(1));
        let b = (&self.texture_bgl, &self.linear_sampler);
        ensure_target(&mut self.half_a, device, b, (hw, hh), "folira-blur-half-a");
        ensure_target(
            &mut self.quarter_a,
            device,
            b,
            (qw, qh),
            "folira-blur-quarter-a",
        );
        ensure_target(
            &mut self.quarter_b,
            device,
            b,
            (qw, qh),
            "folira-blur-quarter-b",
        );
        let (page_idx, slot_x, slot_y, must_clear) = self.atlas.alloc(device, b.0, b.1, qw, qh)?;
        let (src, half_a, quarter_a, quarter_b, atlas) = (
            self.sources[self.source].target.as_ref()?,
            self.half_a.as_ref()?,
            self.quarter_a.as_ref()?,
            self.quarter_b.as_ref()?,
            self.atlas.page(page_idx)?,
        );
        let mut pctx = PassCtx {
            device,
            queue,
            encoder,
            bgl: &self.uniform_bgl,
            uniforms: &mut self.ring[self.ring_idx].uniforms,
        };
        run_downsample(
            &self.downsample_pipeline,
            &mut pctx,
            (src, half_a),
            ([w, h], [hw, hh]),
        );
        run_downsample(
            &self.downsample_pipeline,
            &mut pctx,
            (half_a, quarter_a),
            ([hw, hh], [qw, qh]),
        );
        let sigma_q = ((sigma_full * 0.25).powi(2) - 0.16).max(0.25).sqrt();
        let kernel = gaussian_bilinear_taps(sigma_q);
        run_separable_into_atlas(
            &self.blur_pipeline,
            &mut pctx,
            (quarter_a, quarter_b, atlas),
            SeparableSpec {
                dim: [qw, qh],
                slot: (slot_x, slot_y, must_clear),
                kernel: &kernel,
            },
        );
        Some((page_idx, qw, qh, slot_x, slot_y))
    }
}
