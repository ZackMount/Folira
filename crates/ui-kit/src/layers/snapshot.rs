//! One-shot render of a widget's own paint commands for a native window handoff.
//! No desktop, screen or other viewport pixels are read.
use egui::{
    Context, Id, Rect, Ui,
    emath::TSTransform,
    epaint::{ClippedPrimitive, Primitive},
    layers::ShapeIdx,
};
use egui_wgpu::{RenderState, ScreenDescriptor, wgpu};
use std::sync::{Arc, OnceLock};

#[derive(Default)]
pub struct Snapshot {
    key: Option<Id>,
    state: State,
    pub(crate) surface: Surface,
    pub(crate) in_parent: bool,
}

// The frame stretches with the native window. Text and icons preserve their
// own aspect ratio instead of stretching the painted background with them.
#[derive(Default, Clone, Copy)]
pub(crate) struct Surface {
    pub fill: egui::Color32,
    pub border: egui::Stroke,
    pub radius: f32,
}

#[derive(Default)]
enum State {
    #[default]
    Empty,
    Clipped,
    Recorded(ScreenDescriptor, Vec<ClippedPrimitive>),
    Reading(Readback),
    Ready,
}

struct Readback {
    buffer: wgpu::Buffer,
    size: [u32; 2],
    stride: u32,
    bgra: bool,
    result: Arc<OnceLock<Result<(), wgpu::BufferAsyncError>>>,
}

pub(crate) struct Pixels {
    pub size: [u32; 2],
    pub rgba: Vec<u8>,
}

impl Snapshot {
    pub(crate) fn clipped(&mut self) {
        self.key = None;
        self.state = State::Clipped;
    }

    pub(crate) fn needs(&self, key: Id) -> bool {
        self.key != Some(key)
    }

    pub(crate) fn record(&mut self, ui: &Ui, key: Id, rect: Rect, start: ShapeIdx) {
        let ctx = ui.ctx();
        let ppp = ctx.pixels_per_point();
        let extent = rect.size() * ppp;
        let screen = ScreenDescriptor {
            size_in_pixels: [extent.x.round() as u32, extent.y.round() as u32],
            pixels_per_point: ppp,
        };
        let shift = TSTransform::from_translation(-rect.min.to_vec2());
        let shapes = ctx.graphics(|g| {
            g.get(ui.layer_id())
                .expect("painted widget")
                .all_entries()
                .skip(start.0)
                .cloned()
                .map(|mut item| {
                    item.transform(shift);
                    item
                })
                .collect()
        });
        self.key = Some(key);
        self.state = State::Recorded(screen, ctx.tessellate(shapes, ppp));
    }

    pub(crate) fn cancel(&mut self) {
        self.state = State::Ready;
    }

    pub(crate) fn is_clipped(&self) -> bool {
        matches!(self.state, State::Clipped)
    }

    pub(crate) fn ready(&self) -> bool {
        matches!(self.state, State::Ready | State::Clipped)
    }

    // Run after the immediate viewport has uploaded this pass's icon and text
    // atlases. Poll without waiting for the GPU on the AppKit thread.
    pub(crate) fn advance(
        &mut self,
        ctx: &Context,
        gpu: &RenderState,
    ) -> Result<Option<Pixels>, String> {
        if let State::Recorded(screen, jobs) = &self.state {
            self.state = State::Reading(Readback::submit(gpu, screen, jobs)?);
        }
        let State::Reading(read) = &self.state else {
            return Ok(None);
        };
        gpu.device
            .poll(wgpu::PollType::Poll)
            .map_err(|e| e.to_string())?;
        let Some(result) = read.result.get() else {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            return Ok(None);
        };
        if let Err(error) = result {
            return Err(error.to_string());
        }
        let pixels = read.pixels();
        self.state = State::Ready;
        Ok(Some(pixels))
    }
}

impl Readback {
    fn submit(
        gpu: &RenderState,
        screen: &ScreenDescriptor,
        jobs: &[ClippedPrimitive],
    ) -> Result<Self, String> {
        let device = &gpu.device;
        let [width, height] = screen.size_in_pixels;
        let bgra = match gpu.target_format {
            wgpu::TextureFormat::Bgra8Unorm => true,
            wgpu::TextureFormat::Rgba8Unorm => false,
            format => return Err(format!("Unsupported widget surface {format:?}")),
        };
        if width == 0 || height == 0 || width.max(height) > device.limits().max_texture_dimension_2d
        {
            return Err(format!("Invalid widget surface {width}x{height}"));
        }
        let mut renderer = gpu.renderer.write();
        let available = |item: &ClippedPrimitive| match &item.primitive {
            Primitive::Mesh(mesh) => renderer.texture(&mesh.texture_id).is_some(),
            Primitive::Callback(_) => false,
        };
        if jobs.is_empty() || !jobs.iter().all(available) {
            return Err("Widget textures are unavailable".into());
        }
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let label = Some("Widget handoff");
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: gpu.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label,
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label });
        let commands = renderer.update_buffers(device, &gpu.queue, &mut encoder, jobs, screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label,
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        depth_slice: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            renderer.render(&mut pass, jobs, screen);
        }
        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: None,
                },
            },
            size,
        );
        gpu.queue
            .submit(commands.into_iter().chain([encoder.finish()]));
        let result = Arc::new(OnceLock::new());
        let done = result.clone();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            done.set(r).expect("one mapping per widget");
        });
        Ok(Self {
            buffer,
            size: screen.size_in_pixels,
            stride,
            bgra,
            result,
        })
    }

    fn pixels(&self) -> Pixels {
        let bytes = self.buffer.slice(..).get_mapped_range();
        let row = self.size[0] as usize * 4;
        let mut rgba = Vec::with_capacity(row * self.size[1] as usize);
        for padded in bytes.chunks_exact(self.stride as usize) {
            rgba.extend_from_slice(&padded[..row]);
        }
        if self.bgra {
            for px in rgba.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
            }
        }
        Pixels {
            size: self.size,
            rgba,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, RawInput, pos2, vec2};
    use egui_wgpu::{Renderer, RendererOptions};

    #[test]
    fn metal_widget_readback_preserves_colors_padding_and_only_the_recorded_ink() {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        let adapter = match pollster::block_on(
            instance.request_adapter(&wgpu::RequestAdapterOptions::default()),
        ) {
            Err(wgpu::RequestAdapterError::NotFound { .. }) => return,
            result => result.expect("Metal adapter"),
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
                .expect("Metal device");
        for format in [
            wgpu::TextureFormat::Bgra8Unorm,
            wgpu::TextureFormat::Rgba8Unorm,
        ] {
            let renderer = Renderer::new(&device, format, RendererOptions::default());
            let gpu = RenderState {
                adapter: adapter.clone(),
                available_adapters: Vec::new(),
                device: device.clone(),
                queue: queue.clone(),
                target_format: format,
                renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
            };
            let ctx = Context::default();
            let mut snapshot = Snapshot::default();
            let key = Id::new("test");
            let out = ctx.run(RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let bounds = Rect::from_min_size(pos2(21., 33.), vec2(67., 21.));
                    ui.painter().rect_filled(bounds, 0., Color32::GREEN);
                    let start = ctx.graphics_mut(|g| g.entry(ui.layer_id()).next_idx());
                    ui.painter()
                        .rect_filled(bounds.shrink(4.), 0., Color32::RED);
                    snapshot.record(ui, key, bounds, start);
                });
            });
            for (id, delta) in &out.textures_delta.set {
                gpu.renderer
                    .write()
                    .update_texture(&device, &queue, *id, delta);
            }
            let first = snapshot.advance(&ctx, &gpu).expect("submitted");
            let pixels = first.unwrap_or_else(|| {
                device
                    .poll(wgpu::PollType::Wait {
                        submission_index: None,
                        timeout: Some(std::time::Duration::from_secs(5)),
                    })
                    .expect("submit");
                snapshot
                    .advance(&ctx, &gpu)
                    .expect("readback")
                    .expect("pixels")
            });
            assert_eq!(pixels.size, [67, 21]);
            assert_eq!(pixels.rgba.len(), 67 * 21 * 4);
            let data = pixels.rgba.as_chunks::<4>().0;
            assert_eq!(data[0], [0; 4]);
            assert_eq!(data[67 * 10 + 32], [255, 0, 0, 255]);
            assert_eq!(data[67 * 21 - 1], [0; 4]);
            assert!(snapshot.ready() && !snapshot.needs(key));
            snapshot.clipped();
            assert!(snapshot.is_clipped() && snapshot.needs(key));
        }
    }
}
