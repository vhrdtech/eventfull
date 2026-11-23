//! The direct path's GPU side: five pipelines of `lanes.wgsl` and an egui paint callback per lane that uploads the
//! lane's instances once a frame for all lanes and draws them inside egui's render pass.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};

use super::build::{Column, Instances, Shape};
use super::device::FORMAT;

/// Bytes of one shape instance, one column and one envelope's uniform.
const SHAPE_BYTES: u64 = std::mem::size_of::<Shape>() as u64;
const COLUMN_BYTES: u64 = std::mem::size_of::<Column>() as u64;
const ENV_BYTES: u64 = 64;
/// The globals' uniform: the screen size and padding.
const GLOBALS_BYTES: u64 = 16;

/// A buffer that grows to what a frame needs.
struct Grow {
    buffer: wgpu::Buffer,
    usage: wgpu::BufferUsages,
    label: &'static str,
}

impl Grow {
    fn new(device: &wgpu::Device, label: &'static str, usage: wgpu::BufferUsages) -> Self {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        Self {
            buffer: device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size: 1 << 16,
                usage,
                mapped_at_creation: false,
            }),
            usage,
            label,
        }
    }

    /// Makes room for `size` bytes; true when the buffer was replaced.
    fn reserve(&mut self, device: &wgpu::Device, size: u64) -> bool {
        if size <= self.buffer.size() {
            return false;
        }
        let size = size.next_power_of_two();
        self.buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(self.label),
            size,
            usage: self.usage,
            mapped_at_creation: false,
        });
        true
    }
}

/// Where one lane's instances landed this frame.
#[derive(Clone, Copy)]
struct Placed {
    before: u64,
    columns: u64,
    envs: u64,
    after: u64,
}

/// The pipelines and buffers, kept in egui's callback resources.
pub(crate) struct Direct {
    shapes_pipe: wgpu::RenderPipeline,
    band_pipe: wgpu::RenderPipeline,
    mean_pipe: wgpu::RenderPipeline,
    edge_max_pipe: wgpu::RenderPipeline,
    edge_min_pipe: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    globals_group: wgpu::BindGroup,
    env_layout: wgpu::BindGroupLayout,
    env_group: wgpu::BindGroup,
    env_stride: u64,
    shapes: Grow,
    columns: Grow,
    envs: Grow,
    pending: Vec<Arc<Instances>>,
    placed: HashMap<usize, Placed>,
    /// Bytes written to the GPU this frame.
    pub(crate) uploaded: Arc<AtomicU64>,
}

fn key(lanes: &Arc<Instances>) -> usize {
    Arc::as_ptr(lanes) as usize
}

impl Direct {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lanes"),
            source: wgpu::ShaderSource::Wgsl(include_str!("lanes.wgsl").into()),
        });
        let uniform = |dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let globals_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("globals"), entries: &[uniform(false)] });
        let env_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("env"), entries: &[uniform(true)] });
        let shapes_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("shapes"),
            bind_group_layouts: &[Some(&globals_layout)],
            immediate_size: 0,
        });
        let env_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("envelopes"),
            bind_group_layouts: &[Some(&globals_layout), Some(&env_layout)],
            immediate_size: 0,
        });
        let shape_attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Uint32x4];
        let column_attrs0 = wgpu::vertex_attr_array![0 => Float32x4];
        let column_attrs1 = wgpu::vertex_attr_array![1 => Float32x4];
        let column_attrs2 = wgpu::vertex_attr_array![2 => Float32x4];
        let column_attrs3 = wgpu::vertex_attr_array![3 => Float32x4];
        let pipe = |label: &str, pl: &wgpu::PipelineLayout, vs: &str, fs: &str, buffers: &[Option<wgpu::VertexBufferLayout>]| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(pl),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: FORMAT,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let shapes_pipe = pipe("shapes", &shapes_layout, "vs_shape", "fs_shape", &[Some(layout(SHAPE_BYTES, &shape_attrs))]);
        let band_pipe = pipe("bands", &env_pipeline_layout, "vs_band", "fs_band", &[Some(layout(COLUMN_BYTES, &column_attrs0))]);
        let pairs = [
            Some(layout(COLUMN_BYTES, &column_attrs0)),
            Some(layout(COLUMN_BYTES, &column_attrs1)),
        ];
        let mean_pipe = pipe("means", &env_pipeline_layout, "vs_mean", "fs_mean", &pairs);
        // a piece of an edge with the columns before and after it, for its joins
        let fours = [
            Some(layout(COLUMN_BYTES, &column_attrs0)),
            Some(layout(COLUMN_BYTES, &column_attrs1)),
            Some(layout(COLUMN_BYTES, &column_attrs2)),
            Some(layout(COLUMN_BYTES, &column_attrs3)),
        ];
        let edge_max_pipe = pipe("edges max", &env_pipeline_layout, "vs_edge_max", "fs_edge", &fours);
        let edge_min_pipe = pipe("edges min", &env_pipeline_layout, "vs_edge_min", "fs_edge", &fours);
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: GLOBALS_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let globals_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("globals"),
            layout: &globals_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: globals.as_entire_binding() }],
        });
        let envs = Grow::new(device, "envelopes", wgpu::BufferUsages::UNIFORM);
        let env_stride = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(ENV_BYTES);
        let env_group = env_group(device, &env_layout, &envs.buffer);
        Self {
            shapes_pipe,
            band_pipe,
            mean_pipe,
            edge_max_pipe,
            edge_min_pipe,
            globals,
            globals_group,
            env_layout,
            env_group,
            env_stride,
            shapes: Grow::new(device, "shapes", wgpu::BufferUsages::VERTEX),
            columns: Grow::new(device, "columns", wgpu::BufferUsages::VERTEX),
            envs,
            pending: Vec::new(),
            placed: HashMap::new(),
            uploaded: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Writes every lane given this frame into the buffers, one write per buffer.
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        self.placed.clear();
        let (mut shapes, mut columns, mut envs) = (Vec::<u8>::new(), Vec::<u8>::new(), Vec::<u8>::new());
        for lanes in self.pending.drain(..) {
            let before = shapes.len() as u64;
            shapes.extend_from_slice(bytemuck::cast_slice(&lanes.before));
            let after = shapes.len() as u64;
            shapes.extend_from_slice(bytemuck::cast_slice(&lanes.after));
            let c = columns.len() as u64;
            columns.extend_from_slice(bytemuck::cast_slice(&lanes.columns));
            let e = envs.len() as u64;
            for d in &lanes.envs {
                envs.extend_from_slice(bytemuck::cast_slice(&d.uniform));
                envs.resize(envs.len() + (self.env_stride - ENV_BYTES) as usize, 0);
            }
            self.placed.insert(key(&lanes), Placed { before, columns: c, envs: e, after });
        }
        self.shapes.reserve(device, shapes.len() as u64);
        self.columns.reserve(device, columns.len() as u64);
        if self.envs.reserve(device, envs.len() as u64) {
            self.env_group = env_group(device, &self.env_layout, &self.envs.buffer);
        }
        for (g, bytes) in [(&self.shapes, &shapes), (&self.columns, &columns), (&self.envs, &envs)] {
            if !bytes.is_empty() {
                queue.write_buffer(&g.buffer, 0, bytes);
            }
        }
        self.uploaded.fetch_add((shapes.len() + columns.len() + envs.len()) as u64, Ordering::Relaxed);
    }
}

fn layout(stride: u64, attributes: &[wgpu::VertexAttribute]) -> wgpu::VertexBufferLayout<'_> {
    wgpu::VertexBufferLayout {
        array_stride: stride,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes,
    }
}

fn env_group(device: &wgpu::Device, layout: &wgpu::BindGroupLayout, buffer: &wgpu::Buffer) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("env"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer, offset: 0, size: wgpu::BufferSize::new(ENV_BYTES) }),
        }],
    })
}

/// One lane's paint callback.
pub(crate) struct LaneCallback(pub(crate) Arc<Instances>);

impl CallbackTrait for LaneCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(d) = resources.get_mut::<Direct>() {
            if d.pending.is_empty() {
                let size = [screen.size_in_pixels[0] as f32, screen.size_in_pixels[1] as f32, 0.0, 0.0];
                queue.write_buffer(&d.globals, 0, bytemuck::cast_slice(&size));
                d.uploaded.fetch_add(GLOBALS_BYTES, Ordering::Relaxed);
            }
            d.pending.push(self.0.clone());
        }
        Vec::new()
    }

    fn finish_prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(d) = resources.get_mut::<Direct>()
            && !d.pending.is_empty()
        {
            d.upload(device, queue);
        }
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(d) = resources.get::<Direct>() else { return };
        let Some(p) = d.placed.get(&key(&self.0)) else { return };
        let lanes = &self.0;
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        pass.set_bind_group(0, &d.globals_group, &[]);
        let shapes = |pass: &mut wgpu::RenderPass<'static>, at: u64, n: usize| {
            if n > 0 {
                pass.set_pipeline(&d.shapes_pipe);
                pass.set_vertex_buffer(0, d.shapes.buffer.slice(at..at + n as u64 * SHAPE_BYTES));
                pass.draw(0..6, 0..n as u32);
            }
        };
        shapes(pass, p.before, lanes.before.len());
        for (k, e) in lanes.envs.iter().enumerate() {
            let offset = (p.envs + k as u64 * d.env_stride) as u32;
            let n = e.columns.end - e.columns.start;
            let at = p.columns + u64::from(e.columns.start) * COLUMN_BYTES;
            let end = p.columns + u64::from(e.columns.end) * COLUMN_BYTES;
            pass.set_bind_group(1, &d.env_group, &[offset]);
            let band = p.columns + u64::from(e.band.start) * COLUMN_BYTES..p.columns + u64::from(e.band.end) * COLUMN_BYTES;
            pass.set_pipeline(&d.band_pipe);
            pass.set_vertex_buffer(0, d.columns.buffer.slice(band));
            pass.draw(0..6, 0..e.band.end - e.band.start);
            if n > 1 {
                // the edges, then the mean over them, as the painter draws them; an edge's piece k reads columns
                // k - 1 to k + 2, the first from the column before the envelope's, the last from its band's pixels
                for (slot, from) in (0u64..).zip([at - COLUMN_BYTES, at, at + COLUMN_BYTES, at + 2 * COLUMN_BYTES]) {
                    pass.set_vertex_buffer(slot as u32, d.columns.buffer.slice(from..from + u64::from(n - 1) * COLUMN_BYTES));
                }
                for pipe in [&d.edge_max_pipe, &d.edge_min_pipe] {
                    pass.set_pipeline(pipe);
                    pass.draw(0..24, 0..n - 1);
                }
                pass.set_vertex_buffer(0, d.columns.buffer.slice(at..end));
                pass.set_vertex_buffer(1, d.columns.buffer.slice(at + COLUMN_BYTES..end));
                pass.set_pipeline(&d.mean_pipe);
                pass.draw(0..6, 0..n - 1);
            }
        }
        shapes(pass, p.after, lanes.after.len());
    }
}
