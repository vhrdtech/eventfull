//! The GPU side of [GpuPictures](super::GpuPictures): the pipeline, a picture's planes as textures kept by its
//! `Arc`, and each slot's draws in egui's render pass.

use std::collections::HashMap;
use std::sync::Arc;

use egui::mutex::Mutex;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};
use eventfull_picture::{Matrix, Picture, PixelFormat, Range};
use ve_gpu::{COMMON_WGSL, GrowBuffer, ScreenUniform, Target};

const PICTURES_WGSL: &str = include_str!("pictures.wgsl");

/// Bytes of a draw: its rect and its part of the picture, eight f32.
const DRAW_BYTES: u64 = 32;
/// Bytes of a picture's conversion uniform: four vec4.
const CONVERSION_BYTES: u64 = 64;
/// The most texture bytes kept for pictures not drawn in the current pass.
pub(crate) const TEXTURE_BYTES_MAX: u64 = 256 << 20;
/// The most pictures kept on the GPU.
pub(crate) const PICTURES_KEPT_MAX: usize = 512;

/// One picture drawn: where in points and which part of it.
#[derive(Debug, Clone)]
pub(crate) struct Draw {
    pub picture: Arc<Picture>,
    /// Left, top, right, bottom, points.
    pub rect: [f32; 4],
    /// u0, v0, u1, v1.
    pub uv: [f32; 4],
}

/// A slot's draws for one pass, filled on the CPU and read in prepare and paint.
#[derive(Debug, Default)]
pub(crate) struct SlotDraws {
    pub draws: Vec<Draw>,
    pub pass: u64,
    /// Bytes of the draws, kept for their room.
    bytes: Vec<u8>,
    /// The texture key of each draw uploaded, none for a picture past the device's limits.
    keys: Vec<Option<usize>>,
    /// The draws on the GPU, made at the first prepare.
    buffer: Option<GrowBuffer>,
}

/// One paint callback's state: its draws and its own instance buffer.
#[derive(Default)]
pub(crate) struct Slot {
    pub draws: Mutex<SlotDraws>,
}

/// The callback egui runs for a slot.
pub(crate) struct SlotCallback(pub Arc<Slot>);

/// A picture's textures, bind group and when it was last drawn.
struct Uploaded {
    /// Kept so its address stays the key.
    _picture: Arc<Picture>,
    group: wgpu::BindGroup,
    bytes: u64,
    pass: u64,
}

/// Pipelines and pictures kept in egui_wgpu's callback resources.
pub(crate) struct PicturesRenderer {
    target: Target,
    screen: ScreenUniform,
    pipeline: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    pictures: HashMap<usize, Uploaded>,
    bytes: u64,
    pass: u64,
}

impl PicturesRenderer {
    pub(crate) fn install(render_state: &egui_wgpu::RenderState) {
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
            label: Some("eventfull pictures"),
            source: wgpu::ShaderSource::Wgsl(format!("{COMMON_WGSL}\n{PICTURES_WGSL}").into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eventfull picture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: wgpu::BufferSize::new(CONVERSION_BYTES),
                    },
                    count: None,
                },
                texture(1),
                texture(2),
                texture(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("eventfull pictures"),
            bind_group_layouts: &[Some(screen.layout()), Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("eventfull pictures"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: DRAW_BYTES,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &attributes,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: target.depth_stencil(),
            multisample: target.multisample(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(target.color_target())],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("eventfull pictures"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        Self {
            target,
            screen,
            pipeline,
            layout,
            sampler,
            pictures: HashMap::new(),
            bytes: 0,
            pass: 0,
        }
    }

    /// The key of `picture`, uploaded if it is not yet; none when it is larger than the device takes.
    fn upload(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, picture: &Arc<Picture>, pass: u64) -> Option<usize> {
        let key = Arc::as_ptr(picture) as usize;
        if let Some(u) = self.pictures.get_mut(&key) {
            u.pass = pass;
            return Some(key);
        }
        let side_max = device.limits().max_texture_dimension_2d;
        if picture.width() > side_max || picture.height() > side_max {
            return None;
        }
        let format = picture.format();
        let mut views = Vec::with_capacity(3);
        let mut bytes = 0;
        for (i, plane) in picture.planes().iter().enumerate() {
            let [w, h] = picture.plane_size(i);
            let texel = format.texel_bytes(i);
            let rgb = format == PixelFormat::Rgb;
            let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("eventfull picture plane"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: match (format, texel) {
                    // RGB has no texture format of its own: it is uploaded as RGBA
                    (PixelFormat::Rgb | PixelFormat::Rgba, _) => wgpu::TextureFormat::Rgba8Unorm,
                    (_, 2) => wgpu::TextureFormat::Rg8Unorm,
                    _ => wgpu::TextureFormat::R8Unorm,
                },
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            // Picture::new checked that the plane holds its rows
            let used = (u64::from(plane.stride) * u64::from(h - 1) + u64::from(w * texel)) as usize;
            let rows = plane.data.get(..used)?;
            let expanded;
            let (data, stride, texel) = if rgb {
                expanded = rgb_to_rgba(rows, plane.stride as usize, w as usize, h as usize)?;
                (expanded.as_slice(), w * 4, 4)
            } else {
                (rows, plane.stride, texel)
            };
            let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: Some(h) };
            queue.write_texture(texture.as_image_copy(), data, layout, size);
            views.push(texture.create_view(&wgpu::TextureViewDescriptor::default()));
            bytes += u64::from(w) * u64::from(h) * u64::from(texel);
        }
        // the shader reads three views: NV12's chroma plane serves U and V, gray and RGBA's texture all three
        match format {
            PixelFormat::Nv12 => views.push(views.get(1)?.clone()),
            PixelFormat::Gray | PixelFormat::Rgb | PixelFormat::Rgba => {
                let one = views.first()?.clone();
                views.extend([one.clone(), one]);
            }
            PixelFormat::I420 => {}
        }
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eventfull picture conversion"),
            size: CONVERSION_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, &conversion(picture));
        let [y, u, v] = [views.first()?, views.get(1)?, views.get(2)?];
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eventfull picture"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(y) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(u) },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(v) },
                wgpu::BindGroupEntry {
                    binding: 4,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
            ],
        });
        self.bytes += bytes;
        self.pictures.insert(key, Uploaded { _picture: Arc::clone(picture), group, bytes, pass });
        Some(key)
    }

    /// A new pass: pictures not drawn in the last one go, oldest first, while more are kept than the limits allow.
    fn start_pass(&mut self, pass: u64) {
        if pass == self.pass {
            return;
        }
        self.pass = pass;
        if self.bytes <= TEXTURE_BYTES_MAX && self.pictures.len() <= PICTURES_KEPT_MAX {
            return;
        }
        let mut old: Vec<(u64, usize)> = self.pictures.iter().filter(|(_, u)| u.pass + 1 < pass).map(|(k, u)| (u.pass, *k)).collect();
        old.sort_unstable();
        for (_, key) in old {
            if self.bytes <= TEXTURE_BYTES_MAX && self.pictures.len() <= PICTURES_KEPT_MAX {
                break;
            }
            if let Some(u) = self.pictures.remove(&key) {
                self.bytes -= u.bytes;
            }
        }
    }

    /// Pictures kept on the GPU and their texture bytes.
    pub(crate) fn kept(&self) -> (usize, u64) {
        (self.pictures.len(), self.bytes)
    }
}

/// RGB rows `stride` bytes apart as tight RGBA rows with alpha 255.
fn rgb_to_rgba(rows: &[u8], stride: usize, w: usize, h: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = rows.get(y * stride..y * stride + w * 3)?;
        out.extend(row.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]));
    }
    Some(out)
}

/// The conversion uniform of `picture`: the matrix rows with the chroma's zero, then the form.
fn conversion(picture: &Picture) -> Vec<u8> {
    let c = picture.colour();
    let (kr, kb) = match c.matrix {
        Matrix::Bt601 => (0.299_f32, 0.114_f32),
        Matrix::Bt709 => (0.2126, 0.0722),
        Matrix::Bt2020 => (0.2627, 0.0593),
    };
    let kg = 1.0 - kr - kb;
    let rows = [
        [1.0, 0.0, 2.0 - 2.0 * kr],
        [1.0, -(2.0 - 2.0 * kb) * kb / kg, -(2.0 - 2.0 * kr) * kr / kg],
        [1.0, 2.0 - 2.0 * kb, 0.0],
    ];
    let (y_offset, y_scale, c_scale) = match c.range {
        Range::Limited => (16.0 / 255.0, 255.0 / 219.0, 255.0 / 224.0),
        Range::Full => (0.0, 1.0, 1.0),
    };
    let layout = match picture.format() {
        PixelFormat::I420 => 0.0,
        PixelFormat::Nv12 => 1.0,
        PixelFormat::Gray => 2.0,
        PixelFormat::Rgb | PixelFormat::Rgba => 3.0,
    };
    let zero = 128.0 / 255.0;
    let [r, g, b] = rows;
    let values = [
        r[0], r[1], r[2], zero, g[0], g[1], g[2], 0.0, b[0], b[1], b[2], 0.0, layout, y_offset, y_scale, c_scale,
    ];
    values.iter().flat_map(|v: &f32| v.to_le_bytes()).collect()
}

impl CallbackTrait for SlotCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let _marked = logweaver_marks::span!(Level::Debug, "gpu.prepare.pictures");
        let Some(r) = resources.get_mut::<PicturesRenderer>() else {
            return Vec::new();
        };
        let mut guard = self.0.draws.lock();
        let s = &mut *guard;
        r.start_pass(s.pass);
        r.screen.write(queue, screen, r.target.is_linear());
        s.bytes.clear();
        s.keys.clear();
        for d in &s.draws {
            s.keys.push(r.upload(device, queue, &d.picture, s.pass));
            s.bytes.extend(d.rect.iter().chain(&d.uv).flat_map(|v| v.to_le_bytes()));
        }
        let buffer = s
            .buffer
            .get_or_insert_with(|| GrowBuffer::new(device, "eventfull pictures", wgpu::BufferUsages::VERTEX));
        buffer.write(device, queue, &s.bytes);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(r) = resources.get::<PicturesRenderer>() else { return };
        let s = self.0.draws.lock();
        let Some(buffer) = s.buffer.as_ref().map(|b| b.buffer().clone()) else {
            return;
        };
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        pass.set_pipeline(&r.pipeline);
        pass.set_bind_group(0, r.screen.group(), &[]);
        pass.set_vertex_buffer(0, buffer.slice(..));
        for (i, key) in s.keys.iter().enumerate() {
            let Some(u) = key.and_then(|k| r.pictures.get(&k)) else { continue };
            pass.set_bind_group(1, &u.group, &[]);
            let i = i as u32;
            pass.draw(0..6, i..i + 1);
        }
    }
}
