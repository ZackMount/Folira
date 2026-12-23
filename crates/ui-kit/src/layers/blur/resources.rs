use super::pack::{GaussianKernel, pack_blur_uniforms, pack_downsample_uniforms};
use egui_wgpu::wgpu;
use std::num::NonZeroU64;

pub(super) const SCRATCH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub(super) const UNIFORM_STRIDE: u64 = 256;
pub(super) const MAX_ATLAS_DIM: u32 = 4096;

// Each viewport shares these surfaces. Only immutable replays keep the
// same mesh allocation. Weak identity cannot alias a recycled page.
struct RasterKey {
    meshes: std::sync::Weak<[super::gpu::CapturedMesh]>,
    bounds: egui::Rect,
    scale: u32,
}

#[derive(Default)]
pub(super) struct RasterTarget {
    pub(super) target: Option<RenderTarget>,
    key: Option<RasterKey>,
}

impl RasterTarget {
    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        bind: (&wgpu::BindGroupLayout, &wgpu::Sampler),
        size: (u32, u32),
        job: &super::gpu::BlurJob<'_>,
        scale: f32,
    ) -> bool {
        let meshes = std::sync::Arc::downgrade(job.meshes);
        if self.key.as_ref().is_some_and(|old| {
            old.meshes.ptr_eq(&meshes) && old.bounds == job.roi_pt && old.scale == scale.to_bits()
        }) {
            return false;
        }
        ensure_target(&mut self.target, device, bind, size, "folira-blur-src");
        self.key = Some(RasterKey {
            meshes,
            bounds: job.roi_pt,
            scale: scale.to_bits(),
        });
        true
    }
}

pub(super) struct RenderTarget {
    pub(super) view: wgpu::TextureView,
    pub(super) bind_group: wgpu::BindGroup,
    pub(super) width: u32,
    pub(super) height: u32,
}

impl RenderTarget {
    pub(super) fn new(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        width: u32,
        height: u32,
        label: &str,
    ) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SCRATCH_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout: bgl,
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
        Self {
            view,
            bind_group,
            width,
            height,
        }
    }
}

pub(super) struct ShelfAtlas {
    pages: Vec<RenderTarget>,
    page_idx: usize,
    cursor_x: u32,
    cursor_y: u32,
    row_h: u32,
    cleared_pages: usize,
}

impl ShelfAtlas {
    pub(super) const fn new() -> Self {
        Self {
            pages: Vec::new(),
            page_idx: 0,
            cursor_x: 0,
            cursor_y: 0,
            row_h: 0,
            cleared_pages: 0,
        }
    }

    pub(super) fn clear_all(&mut self) {
        self.pages.clear();
        self.reset_frame();
    }

    pub(super) fn reset_frame(&mut self) {
        self.page_idx = 0;
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.row_h = 0;
        self.cleared_pages = 0;
    }

    pub(super) fn page(&self, idx: usize) -> Option<&RenderTarget> {
        self.pages.get(idx)
    }

    pub(super) fn alloc(
        &mut self,
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        w: u32,
        h: u32,
    ) -> Option<(usize, u32, u32, bool)> {
        let pad_w = w.saturating_add(2);
        let pad_h = h.saturating_add(2);
        if pad_w > MAX_ATLAS_DIM || pad_h > MAX_ATLAS_DIM {
            return None;
        }
        // Try fitting into the active atlas page first.
        if let Some(t) = self.pages.get(self.page_idx) {
            let fits_row = self.cursor_x + pad_w <= t.width && self.cursor_y + pad_h <= t.height;
            let fits_next = pad_w <= t.width && self.cursor_y + self.row_h + pad_h <= t.height;
            if fits_row || fits_next {
                return self.commit_slot(pad_w, pad_h);
            }
            // Grow the page in place only if nothing has been drawn onto it yet this frame;
            // otherwise preserve existing draws on this page and spill cleanly to the next page.
            if self.cleared_pages <= self.page_idx {
                let next_w = bucket_dim(t.width.max(pad_w + 64), MAX_ATLAS_DIM);
                let next_h = bucket_dim(t.height.max(pad_h + 64), MAX_ATLAS_DIM);
                self.pages[self.page_idx] = RenderTarget::new(
                    device,
                    bgl,
                    sampler,
                    next_w,
                    next_h,
                    "folira-blur-result-atlas",
                );
                self.cursor_x = 0;
                self.cursor_y = 0;
                self.row_h = 0;
                return self.commit_slot(pad_w, pad_h);
            }
            self.page_idx += 1;
            self.cursor_x = 0;
            self.cursor_y = 0;
            self.row_h = 0;
        }
        // Reuse an already-allocated overflow page if large enough, else allocate/grow it once.
        let need_alloc = self
            .pages
            .get(self.page_idx)
            .is_none_or(|t| t.width < pad_w || t.height < pad_h);
        if need_alloc {
            let cur_w = self.pages.get(self.page_idx).map_or(512, |t| t.width);
            let cur_h = self.pages.get(self.page_idx).map_or(512, |t| t.height);
            let next_w = bucket_dim(cur_w.max(pad_w + 64), MAX_ATLAS_DIM);
            let next_h = bucket_dim(cur_h.max(pad_h + 64), MAX_ATLAS_DIM);
            let rt = RenderTarget::new(
                device,
                bgl,
                sampler,
                next_w,
                next_h,
                "folira-blur-result-atlas",
            );
            if self.page_idx < self.pages.len() {
                self.pages[self.page_idx] = rt;
            } else {
                self.pages.push(rt);
            }
        }
        self.commit_slot(pad_w, pad_h)
    }

    fn commit_slot(&mut self, pad_w: u32, pad_h: u32) -> Option<(usize, u32, u32, bool)> {
        let target = self.pages.get(self.page_idx)?;
        if self.cursor_x + pad_w > target.width {
            self.cursor_x = 0;
            self.cursor_y += self.row_h;
            self.row_h = 0;
        }
        if self.cursor_y + pad_h > target.height {
            return None;
        }
        let slot_x = self.cursor_x + 1;
        let slot_y = self.cursor_y + 1;
        self.cursor_x += pad_w;
        self.row_h = self.row_h.max(pad_h);
        let must_clear = self.cleared_pages <= self.page_idx;
        if must_clear {
            self.cleared_pages = self.page_idx + 1;
        }
        Some((self.page_idx, slot_x, slot_y, must_clear))
    }
}

pub(super) struct UniformArena {
    buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    capacity_slots: u32,
    pub(super) used_slots: u32,
    pending: Vec<u8>,
}

impl UniformArena {
    pub(super) fn new(device: &wgpu::Device, bgl: &wgpu::BindGroupLayout, slots: u32) -> Self {
        let size = u64::from(slots) * UNIFORM_STRIDE;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("folira-blur-uniforms"),
            size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("folira-blur-uniform-bg"),
            layout: bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buffer,
                    offset: 0,
                    size: NonZeroU64::new(UNIFORM_STRIDE),
                }),
            }],
        });
        Self {
            buffer,
            bind_group,
            capacity_slots: slots,
            used_slots: 0,
            pending: Vec::with_capacity(slots as usize * UNIFORM_STRIDE as usize),
        }
    }

    pub(super) fn reset(&mut self) {
        self.used_slots = 0;
        self.pending.clear();
    }

    pub(super) fn write(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bgl: &wgpu::BindGroupLayout,
        bytes: &[u8],
    ) -> (wgpu::BindGroup, u32) {
        let stride = UNIFORM_STRIDE as usize;
        debug_assert!(bytes.len() <= stride);
        if self.used_slots >= self.capacity_slots {
            // Flush prior writes into the outgoing buffer so earlier callbacks keep valid data.
            self.flush(queue);
            *self = Self::new(device, bgl, self.capacity_slots.saturating_mul(2).max(128));
        }
        let offset = self.used_slots * UNIFORM_STRIDE as u32;
        self.used_slots += 1;
        let base = self.pending.len();
        self.pending.extend_from_slice(bytes);
        self.pending.resize(base + stride, 0);
        (self.bind_group.clone(), offset)
    }

    pub(super) fn flush(&mut self, queue: &wgpu::Queue) {
        if !self.pending.is_empty() {
            queue.write_buffer(&self.buffer, 0, &self.pending);
            self.pending.clear();
        }
    }
}

pub(super) struct StagingBuffer {
    buffer: wgpu::Buffer,
    capacity: u64,
    pub(super) used: u64,
    pending: Vec<u8>,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl StagingBuffer {
    pub(super) fn new(
        device: &wgpu::Device,
        capacity: u64,
        usage: wgpu::BufferUsages,
        label: &'static str,
    ) -> Self {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: capacity,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self {
            buffer,
            capacity,
            used: 0,
            pending: Vec::new(),
            usage,
            label,
        }
    }

    pub(super) fn reset(&mut self) {
        self.used = 0;
        self.pending.clear();
    }

    pub(super) fn push(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bytes: &[u8],
    ) -> (wgpu::Buffer, u64, u64) {
        let align_offset = (self.used + 3) & !3;
        let len = bytes.len() as u64;
        if align_offset + len > self.capacity {
            // Flush prior draws referencing the outgoing buffer before replacing it.
            self.flush(queue);
            let next_cap = (self.capacity * 2).max(len.next_power_of_two()).max(4096);
            *self = Self::new(device, next_cap, self.usage, self.label);
            self.pending.extend_from_slice(bytes);
            self.used = len;
            return (self.buffer.clone(), 0, len);
        }
        self.pending.resize(align_offset as usize, 0);
        self.pending.extend_from_slice(bytes);
        self.used = align_offset + len;
        (self.buffer.clone(), align_offset, len)
    }

    pub(super) fn flush(&mut self, queue: &wgpu::Queue) {
        if !self.pending.is_empty() {
            // `queue.write_buffer` requires 4-byte aligned copy length.
            let padded = (self.pending.len() + 3) & !3;
            self.pending.resize(padded, 0);
            queue.write_buffer(&self.buffer, 0, &self.pending);
            self.pending.clear();
        }
    }
}

/// Per-frame GPU upload ring slot so in-flight Metal frames (`desired_maximum_frame_latency = 2`)
/// never race on the same uniform, vertex, or index buffer.
pub(super) struct FrameRingSlot {
    pub(super) uniforms: UniformArena,
    pub(super) vertices: StagingBuffer,
    pub(super) indices: StagingBuffer,
}

impl FrameRingSlot {
    pub(super) fn new(device: &wgpu::Device, uniform_bgl: &wgpu::BindGroupLayout) -> Self {
        Self {
            uniforms: UniformArena::new(device, uniform_bgl, 128),
            vertices: StagingBuffer::new(
                device,
                256 * 1024,
                wgpu::BufferUsages::VERTEX,
                "folira-blur-verts",
            ),
            indices: StagingBuffer::new(
                device,
                128 * 1024,
                wgpu::BufferUsages::INDEX,
                "folira-blur-indices",
            ),
        }
    }

    pub(super) fn reset(&mut self) {
        self.uniforms.reset();
        self.vertices.reset();
        self.indices.reset();
    }

    pub(super) fn flush(&mut self, queue: &wgpu::Queue) {
        self.uniforms.flush(queue);
        self.vertices.flush(queue);
        self.indices.flush(queue);
    }
}

pub(super) fn ensure_target(
    slot: &mut Option<RenderTarget>,
    device: &wgpu::Device,
    bind: (&wgpu::BindGroupLayout, &wgpu::Sampler),
    min_dim: (u32, u32),
    label: &str,
) {
    if slot
        .as_ref()
        .is_some_and(|t| t.width >= min_dim.0 && t.height >= min_dim.1)
    {
        return;
    }
    let w = bucket_dim(min_dim.0, MAX_ATLAS_DIM);
    let h = bucket_dim(min_dim.1, MAX_ATLAS_DIM);
    *slot = Some(RenderTarget::new(device, bind.0, bind.1, w, h, label));
}

fn bucket_dim(dim: u32, max_dim: u32) -> u32 {
    dim.div_ceil(128).saturating_mul(128).clamp(128, max_dim)
}

pub(super) fn run_quad_pass(
    encoder: &mut wgpu::CommandEncoder,
    pipeline: &wgpu::RenderPipeline,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
    rect: [u32; 4],
    uniform: (&wgpu::BindGroup, u32),
    src_bg: &wgpu::BindGroup,
) {
    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("folira-blur-quad-pass"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
            depth_slice: None,
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    });
    pass.set_pipeline(pipeline);
    pass.set_viewport(
        rect[0] as f32,
        rect[1] as f32,
        rect[2] as f32,
        rect[3] as f32,
        0.0,
        1.0,
    );
    pass.set_scissor_rect(rect[0], rect[1], rect[2], rect[3]);
    pass.set_bind_group(0, uniform.0, &[uniform.1]);
    pass.set_bind_group(1, src_bg, &[]);
    pass.draw(0..6, 0..1);
}

pub(super) struct PassCtx<'a> {
    pub(super) device: &'a wgpu::Device,
    pub(super) queue: &'a wgpu::Queue,
    pub(super) encoder: &'a mut wgpu::CommandEncoder,
    pub(super) bgl: &'a wgpu::BindGroupLayout,
    pub(super) uniforms: &'a mut UniformArena,
}

#[derive(Clone, Copy)]
pub(super) struct SeparableSpec<'a> {
    pub(super) dim: [u32; 2],
    pub(super) slot: (u32, u32, bool),
    pub(super) kernel: &'a GaussianKernel,
}

pub(super) fn run_downsample(
    pipeline: &wgpu::RenderPipeline,
    pctx: &mut PassCtx<'_>,
    targets: (&RenderTarget, &RenderTarget),
    dims: ([u32; 2], [u32; 2]),
) {
    let bytes = pack_downsample_uniforms([targets.0.width, targets.0.height], dims.0);
    let uniform = pctx
        .uniforms
        .write(pctx.device, pctx.queue, pctx.bgl, &bytes);
    run_quad_pass(
        pctx.encoder,
        pipeline,
        &targets.1.view,
        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        [0, 0, dims.1[0], dims.1[1]],
        (&uniform.0, uniform.1),
        &targets.0.bind_group,
    );
}

pub(super) fn run_separable_into_atlas(
    pipeline: &wgpu::RenderPipeline,
    pctx: &mut PassCtx<'_>,
    targets: (&RenderTarget, &RenderTarget, &RenderTarget),
    spec: SeparableSpec<'_>,
) {
    let (slot_x, slot_y, clear_atlas) = spec.slot;
    let h_bytes = pack_blur_uniforms(
        [targets.0.width, targets.0.height],
        spec.dim,
        [1.0, 0.0],
        spec.kernel,
    );
    let h_u = pctx
        .uniforms
        .write(pctx.device, pctx.queue, pctx.bgl, &h_bytes);
    run_quad_pass(
        pctx.encoder,
        pipeline,
        &targets.1.view,
        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        [0, 0, spec.dim[0], spec.dim[1]],
        (&h_u.0, h_u.1),
        &targets.0.bind_group,
    );
    let v_bytes = pack_blur_uniforms(
        [targets.1.width, targets.1.height],
        spec.dim,
        [0.0, 1.0],
        spec.kernel,
    );
    let v_u = pctx
        .uniforms
        .write(pctx.device, pctx.queue, pctx.bgl, &v_bytes);
    run_quad_pass(
        pctx.encoder,
        pipeline,
        &targets.2.view,
        if clear_atlas {
            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
        } else {
            wgpu::LoadOp::Load
        },
        [slot_x, slot_y, spec.dim[0], spec.dim[1]],
        (&v_u.0, v_u.1),
        &targets.1.bind_group,
    );
}
