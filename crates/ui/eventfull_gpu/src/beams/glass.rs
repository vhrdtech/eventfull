//! The glass over an XY view's screen (TL-361): one quad with a shader of its own, its numbers written when they change.

use std::sync::Arc;

use egui::mutex::Mutex;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};
use eventfull_timeline::phosphor::GlassFrame;
use ve_gpu::{COMMON_WGSL, ScreenUniform, Target};

use super::gpu::parts;

const GLASS_WGSL: &str = include_str!("glass.wgsl");
/// Bytes of a glass's uniform: three vec4.
const GLASS_BYTES: usize = 48;

/// One screen's glass: what to show, and its uniform on the GPU with the bytes in it.
#[derive(Default)]
struct GlassState {
    frame: Option<GlassFrame>,
    uniform: Option<(wgpu::Buffer, wgpu::BindGroup)>,
    written: Option<[u8; GLASS_BYTES]>,
}

/// One paint callback's glass.
#[derive(Default)]
pub(super) struct GlassSlot(Mutex<GlassState>);

impl GlassSlot {
    pub(super) fn take(&self, frame: &GlassFrame) {
        self.0.lock().frame = Some(*frame);
    }
}

/// The callback egui runs for a slot.
pub(super) struct GlassCallback(pub Arc<GlassSlot>);

/// The pipeline kept in egui_wgpu's callback resources.
pub(super) struct GlassRenderer {
    target: Target,
    screen: ScreenUniform,
    layout: wgpu::BindGroupLayout,
    show: wgpu::RenderPipeline,
}

impl GlassRenderer {
    pub(super) fn install(render_state: &egui_wgpu::RenderState) {
        let target = Target::new(render_state.target_format);
        let mut renderer = render_state.renderer.write();
        if renderer.callback_resources.get::<Self>().is_some_and(|r| r.target == target) {
            return;
        }
        let r = Self::new(&render_state.device, target);
        renderer.callback_resources.insert(r);
    }

    fn new(device: &wgpu::Device, target: Target) -> Self {
        let screen = ScreenUniform::new(device);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("eventfull glass"),
            source: wgpu::ShaderSource::Wgsl(format!("{COMMON_WGSL}\n{GLASS_WGSL}").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eventfull glass"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(GLASS_BYTES as u64),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("eventfull glass"),
            bind_group_layouts: &[Some(screen.layout()), Some(&layout)],
            immediate_size: 0,
        });
        let show = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("eventfull glass"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_glass"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: target.depth_stencil(),
            multisample: target.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_glass"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(target.color_target())],
            }),
            multiview_mask: None,
            cache: None,
        });
        Self { target, screen, layout, show }
    }

    fn uniform(&self, device: &wgpu::Device) -> (wgpu::Buffer, wgpu::BindGroup) {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eventfull glass"),
            size: GLASS_BYTES as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eventfull glass"),
            layout: &self.layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: buffer.as_entire_binding() }],
        });
        (buffer, group)
    }
}

/// `frame` as the shader takes it at `ppp` pixels a point, on the same whole pixels as the beam.
fn bytes(frame: &GlassFrame, ppp: f32) -> [u8; GLASS_BYTES] {
    let origin = (frame.rect.min.to_vec2() * ppp).round();
    let size = (frame.rect.max.to_vec2() * ppp).round() - origin;
    let values = [
        [origin.x, origin.y, size.x.max(1.0), size.y.max(1.0)],
        parts(frame.edge),
        [frame.corner_px * ppp, frame.shade.clamp(0.0, 1.0), 0.0, 0.0],
    ];
    let mut out = [0; GLASS_BYTES];
    for (to, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(values.iter().flatten()) {
        *to = v.to_le_bytes();
    }
    out
}

impl CallbackTrait for GlassCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let _marked = logweaver_marks::span!(Level::Debug, "gpu.prepare.glass");
        let Some(r) = resources.get::<GlassRenderer>() else {
            return Vec::new();
        };
        let mut s = self.0.0.lock();
        let Some(frame) = s.frame else { return Vec::new() };
        r.screen.write(queue, screen, r.target.is_linear());
        let new = bytes(&frame, screen.pixels_per_point);
        let again = s.written != Some(new);
        let (buffer, _) = s.uniform.get_or_insert_with(|| r.uniform(device));
        if again {
            queue.write_buffer(buffer, 0, &new);
            s.written = Some(new);
        }
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(r) = resources.get::<GlassRenderer>() else { return };
        let s = self.0.0.lock();
        let Some((_, group)) = &s.uniform else { return };
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        pass.set_pipeline(&r.show);
        pass.set_bind_group(0, r.screen.group(), &[]);
        pass.set_bind_group(1, group, &[]);
        pass.draw(0..6, 0..1);
    }
}
