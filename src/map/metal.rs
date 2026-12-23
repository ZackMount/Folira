//! Release-only measurement. Wait for completion so queue submission alone
//! cannot masquerade as drawing time.
use crate::{browser::Model, map::Block};
use eframe::egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use std::sync::Arc;
pub(super) struct Frame {
    ctx: egui::Context,
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Renderer,
    target: wgpu::TextureView,
}
impl Frame {
    pub(super) fn new() -> Self {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..Default::default()
        });
        let adapter =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
                .unwrap();
        println!("GPU {:?}", adapter.get_info().name);
        let (device, queue) =
            pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let target = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("Treemap"),
                size: wgpu::Extent3d {
                    width: 1600,
                    height: 600,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let renderer = Renderer::new(&device, format, RendererOptions::default());
        let ctx = egui::Context::default();
        let look = ui_kit::theme::Look::default();
        ui_kit::theme::apply(&ctx, look, ui_kit::theme::Palette::new(true, look.accent));
        Self {
            ctx,
            device,
            queue,
            renderer,
            target,
        }
    }
    pub(super) fn draw(
        &mut self,
        index: &fs_index::VolumeIndex,
        blocks: &Arc<Vec<Block>>,
        model: &Model,
    ) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1600., 600.),
            )),
            ..Default::default()
        };
        let output = self.ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let bounds =
                        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600., 600.));
                    let lod = crate::panels::treemap::LodFrame {
                        blocks: Arc::new(
                            blocks
                                .iter()
                                .copied()
                                .map(crate::map::LodBlock::from_base)
                                .collect(),
                        ),
                        flat_blocks: Arc::clone(blocks),
                        group_alphas: std::collections::HashMap::new(),
                        departing: Vec::new(),
                    };
                    crate::panels::treemap::draw_blocks(
                        ui,
                        index,
                        crate::panels::treemap::DrawTarget {
                            base_blocks: blocks,
                            lod: &lod,
                            layout_size: bounds.size(),
                            layout_revision: index.revision(),
                            bounds,
                            camera: crate::panels::treemap::viewport::CameraView::identity(bounds),
                            prev_camera: None,
                            framing: false,
                            frame_windows: None,
                            hovered: None,
                            panel_focused: false,
                            animate: false,
                        },
                        model,
                    );
                });
        });
        let jobs = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        for (id, delta) in &output.textures_delta.set {
            self.renderer
                .update_texture(&self.device, &self.queue, *id, delta);
        }
        let screen = ScreenDescriptor {
            size_in_pixels: [1600, 600],
            pixels_per_point: 1.,
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let buffers =
            self.renderer
                .update_buffers(&self.device, &self.queue, &mut encoder, &jobs, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.target,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, &jobs, &screen);
        }
        self.queue
            .submit(buffers.into_iter().chain([encoder.finish()]));
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        for id in output.textures_delta.free {
            self.renderer.free_texture(&id);
        }
    }
}
