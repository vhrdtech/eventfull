//! The GPU side of [Beams](super::Beams): the pipelines, and each beam's textures and the segments drawn into them.

use std::sync::Arc;

use egui::mutex::Mutex;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};
use eventfull_timeline::phosphor::BeamFrame;
use eventfull_view::xy::{BeamSegment, SPOT_SIGMA_PX};
use ve_gpu::{COMMON_WGSL, GrowBuffer, ScreenUniform, Target};

use super::BeamStats;

const BEAMS_WGSL: &str = include_str!("beams.wgsl");
/// Light is added in half floats: every wgpu backend blends them, and few blend whole ones.
const LIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// Bytes of a segment: its ends and its light, six f32.
const SEGMENT_BYTES: usize = 24;
/// Bytes of a beam's uniform: six vec4.
const BEAM_BYTES: u64 = 96;
/// The spread of the halo, in points; it reaches [LIGHT_MARGIN_PX](eventfull_view::xy::LIGHT_MARGIN_PX).
const HALO_SIGMA_PX: f32 = 4.0;
/// The size of a halo texel, in points: half the halo's spread, so its bilinear steps do not show.
const HALO_TEXEL_PX: f32 = 2.0;
/// The spread of the light in the glass, in points, and the halo's texels under one of its own each way.
const SPREAD_SIGMA_PX: f32 = 24.0;
const SPREAD_STEP: u32 = 4;

/// What a beam's texture was drawn for: another one draws it again whole.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drawn {
    version: u64,
    size_px: [u32; 2],
    centre_px: [f32; 2],
    ppp: f32,
    light_unit: f32,
}

/// One beam: what it is to show, filled on the CPU, and its light on the GPU.
struct BeamState {
    /// The segments since the beam's version, as the vertex buffer takes them.
    bytes: Vec<u8>,
    version: Option<u64>,
    rect: egui::Rect,
    light_unit: f32,
    gain: f32,
    spread: f32,
    colours: [egui::Color32; 2],
    light: Option<Light>,
}

/// A beam's textures and buffers.
struct Light {
    size_px: [u32; 2],
    light: wgpu::TextureView,
    halo_x: wgpu::TextureView,
    halo: wgpu::TextureView,
    spread_x: wgpu::TextureView,
    spread: wgpu::TextureView,
    uniform: wgpu::Buffer,
    beam_group: wgpu::BindGroup,
    /// What each blur reads: the light, the halo's first pass, the halo, the spread's first pass.
    sources: [wgpu::BindGroup; 4],
    /// The light, its halo and its spread, to show.
    shown: wgpu::BindGroup,
    buffer: GrowBuffer,
    drawn: Option<Drawn>,
    /// Bytes of [BeamState::bytes] in the texture.
    drawn_bytes: usize,
    /// The spread is that of the light as it is.
    spread_drawn: bool,
}

/// One paint callback's beam.
pub(super) struct Slot {
    state: Mutex<BeamState>,
    stats: Arc<Mutex<BeamStats>>,
}

/// The callback egui runs for a slot.
pub(super) struct SlotCallback(pub Arc<Slot>);

impl Slot {
    pub(super) fn new(stats: Arc<Mutex<BeamStats>>) -> Self {
        let state = Mutex::new(BeamState {
            bytes: Vec::new(),
            version: None,
            rect: egui::Rect::NOTHING,
            light_unit: 1.0,
            gain: 0.0,
            spread: 0.0,
            colours: [egui::Color32::TRANSPARENT; 2],
            light: None,
        });
        Self { state, stats }
    }

    /// Takes `frame`'s look and the segments not taken yet.
    pub(super) fn take(&self, frame: &BeamFrame<'_>) {
        let mut guard = self.state.lock();
        let s = &mut *guard;
        if s.version != Some(frame.beam.version()) {
            s.version = Some(frame.beam.version());
            s.bytes.clear();
        }
        let new = frame.beam.segments().get(s.bytes.len() / SEGMENT_BYTES..).unwrap_or_default();
        s.bytes.extend(new.iter().flat_map(segment_bytes));
        s.rect = frame.rect;
        s.light_unit = frame.beam.light_unit();
        s.gain = frame.beam.gain() * frame.exposure;
        s.spread = frame.spread.clamp(0.0, 1.0);
        s.colours = [frame.colour, frame.hot];
    }
}

fn segment_bytes(s: &BeamSegment) -> [u8; SEGMENT_BYTES] {
    let mut out = [0; SEGMENT_BYTES];
    let values = [s.from[0], s.from[1], s.to[0], s.to[1], s.light[0], s.light[1]];
    for (to, v) in out.as_chunks_mut::<4>().0.iter_mut().zip(values) {
        *to = v.to_le_bytes();
    }
    out
}

/// Pipelines kept in egui_wgpu's callback resources.
pub(super) struct BeamsRenderer {
    target: Target,
    screen: ScreenUniform,
    beam_layout: wgpu::BindGroupLayout,
    source_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    segments: wgpu::RenderPipeline,
    halo_x: wgpu::RenderPipeline,
    halo_y: wgpu::RenderPipeline,
    spread_x: wgpu::RenderPipeline,
    spread_y: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
}

impl BeamsRenderer {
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
            label: Some("eventfull beams"),
            source: wgpu::ShaderSource::Wgsl(format!("{COMMON_WGSL}\n{BEAMS_WGSL}").into()),
        });
        let beam_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eventfull beam"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(BEAM_BYTES),
                },
                count: None,
            }],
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
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eventfull beam light"),
            entries: &[
                texture(0),
                texture(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(3),
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("eventfull beams"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });
        let layout = |groups: &[Option<&wgpu::BindGroupLayout>]| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("eventfull beams"),
                bind_group_layouts: groups,
                immediate_size: 0,
            })
        };
        let adding = layout(&[Some(screen.layout()), Some(&beam_layout)]);
        let reading = layout(&[Some(screen.layout()), Some(&beam_layout), Some(&source_layout)]);
        let into_light = |blend| wgpu::ColorTargetState { format: LIGHT_FORMAT, blend, write_mask: wgpu::ColorWrites::RED };
        let add = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        };
        let attributes = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x2];
        let segment_buffer = [Some(wgpu::VertexBufferLayout {
            array_stride: SEGMENT_BYTES as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &attributes,
        })];
        let pipeline = |stage: &Stage<'_>, into: wgpu::ColorTargetState| {
            let shown = stage.vertex == "vs_show";
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(stage.fragment),
                layout: Some(stage.layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(stage.vertex),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: stage.buffers,
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: if shown { target.depth_stencil() } else { None },
                multisample: if shown {
                    target.multisample()
                } else {
                    wgpu::MultisampleState::default()
                },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(stage.fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(into)],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let reads = |vertex, fragment| Stage { layout: &reading, vertex, fragment, buffers: &[] };
        let segments = Stage {
            layout: &adding,
            vertex: "vs_segment",
            fragment: "fs_segment",
            buffers: &segment_buffer,
        };
        Self {
            segments: pipeline(&segments, into_light(Some(wgpu::BlendState { color: add, alpha: add }))),
            halo_x: pipeline(&reads("vs_whole", "fs_halo_x"), into_light(None)),
            halo_y: pipeline(&reads("vs_whole", "fs_halo_y"), into_light(None)),
            spread_x: pipeline(&reads("vs_whole", "fs_spread_x"), into_light(None)),
            spread_y: pipeline(&reads("vs_whole", "fs_spread_y"), into_light(None)),
            show: pipeline(&reads("vs_show", "fs_show"), target.color_target()),
            target,
            screen,
            beam_layout,
            source_layout,
            sampler,
        }
    }

    /// Empty textures for a view of `size_px` pixels at `ppp` a point.
    fn light(&self, device: &wgpu::Device, size_px: [u32; 2], ppp: f32) -> Light {
        let [w, h] = size_px;
        let step = halo_step(ppp);
        let texture = |w: u32, h: u32| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("eventfull beam light"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: LIGHT_FORMAT,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let light = texture(w, h);
        let halo_x = texture(w.div_ceil(step), h);
        let halo = texture(w.div_ceil(step), h.div_ceil(step));
        let wide = step * SPREAD_STEP;
        let spread_x = texture(w.div_ceil(wide), h.div_ceil(step));
        let spread = texture(w.div_ceil(wide), h.div_ceil(wide));
        let source = |[a, b, c]: [&wgpu::TextureView; 3]| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("eventfull beam light"),
                layout: &self.source_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(a) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(b) },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(c) },
                ],
            })
        };
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eventfull beam"),
            size: BEAM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let beam_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("eventfull beam"),
            layout: &self.beam_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
        });
        Light {
            size_px,
            sources: [&light, &halo_x, &halo, &spread_x].map(|t| source([t; 3])),
            shown: source([&light, &halo, &spread]),
            light,
            halo_x,
            halo,
            spread_x,
            spread,
            uniform,
            beam_group,
            buffer: GrowBuffer::new(device, "eventfull beam segments", wgpu::BufferUsages::VERTEX),
            drawn: None,
            drawn_bytes: 0,
            spread_drawn: false,
        }
    }

    /// Adds `count` segments of `l`'s buffer into its light, over what is there or over darkness, and blurs its halo.
    fn draw(&self, encoder: &mut wgpu::CommandEncoder, l: &Light, count: u32, over: wgpu::LoadOp<wgpu::Color>) {
        let mut pass = begin(encoder, &l.light, over);
        pass.set_bind_group(0, self.screen.group(), &[]);
        pass.set_bind_group(1, &l.beam_group, &[]);
        if count > 0 {
            pass.set_pipeline(&self.segments);
            pass.set_vertex_buffer(0, l.buffer.buffer().slice(..));
            pass.draw(0..6, 0..count);
        }
        drop(pass);
        let [from_light, from_x, ..] = &l.sources;
        self.blur(encoder, l, [(&l.halo_x, &self.halo_x, from_light), (&l.halo, &self.halo_y, from_x)]);
    }

    /// Blurs `l`'s halo into the light spread in the glass.
    fn draw_spread(&self, encoder: &mut wgpu::CommandEncoder, l: &Light) {
        let [.., from_halo, from_x] = &l.sources;
        self.blur(encoder, l, [(&l.spread_x, &self.spread_x, from_halo), (&l.spread, &self.spread_y, from_x)]);
    }

    /// Runs the two passes of a blur of `l`, each into a texture, through a pipeline, from a source.
    fn blur(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        l: &Light,
        passes: [(&wgpu::TextureView, &wgpu::RenderPipeline, &wgpu::BindGroup); 2],
    ) {
        for (into, pipeline, source) in passes {
            let mut pass = begin(encoder, into, DARK);
            pass.set_bind_group(0, self.screen.group(), &[]);
            pass.set_bind_group(1, &l.beam_group, &[]);
            pass.set_bind_group(2, source, &[]);
            pass.set_pipeline(pipeline);
            pass.draw(0..3, 0..1);
        }
    }
}

/// The stages of a pipeline.
struct Stage<'a> {
    layout: &'a wgpu::PipelineLayout,
    vertex: &'a str,
    fragment: &'a str,
    buffers: &'a [Option<wgpu::VertexBufferLayout<'a>>],
}

const DARK: wgpu::LoadOp<wgpu::Color> = wgpu::LoadOp::Clear(wgpu::Color::BLACK);

fn begin<'e>(encoder: &'e mut wgpu::CommandEncoder, into: &wgpu::TextureView, load: wgpu::LoadOp<wgpu::Color>) -> wgpu::RenderPass<'e> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("eventfull beam light"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: into,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations { load, store: wgpu::StoreOp::Store },
        })],
        ..wgpu::RenderPassDescriptor::default()
    })
}

/// The pixels under a halo texel each way.
fn halo_step(ppp: f32) -> u32 {
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a small count, at least 1")]
    let step = (HALO_TEXEL_PX * ppp).round().max(1.0) as u32;
    step
}

/// A colour's parts in 0 to 1, gamma, not premultiplied.
pub(super) fn parts(c: egui::Color32) -> [f32; 4] {
    c.to_srgba_unmultiplied().map(|v| f32::from(v) / 255.0)
}

impl CallbackTrait for SlotCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(r) = resources.get::<BeamsRenderer>() else {
            return Vec::new();
        };
        let mut guard = self.0.state.lock();
        let s = &mut *guard;
        let ppp = screen.pixels_per_point;
        let origin = (s.rect.min.to_vec2() * ppp).round();
        let size = (s.rect.max.to_vec2() * ppp).round() - origin;
        let centre = s.rect.center().to_vec2() * ppp - origin;
        let side_max = device.limits().max_texture_dimension_2d;
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "held to a texture's size")]
        let size_px = [size.x, size.y].map(|v| v.clamp(1.0, side_max as f32) as u32);
        let Some(version) = s.version else { return Vec::new() };
        let drawn = Drawn {
            version,
            size_px,
            centre_px: [centre.x, centre.y],
            ppp,
            light_unit: s.light_unit,
        };
        r.screen.write(queue, screen, r.target.is_linear());
        if s.light.as_ref().is_none_or(|l| l.size_px != size_px || l.drawn.is_some_and(|d| d.ppp != ppp)) {
            s.light = Some(r.light(device, size_px, ppp));
        }
        let Some(l) = &mut s.light else { return Vec::new() };
        let [w, h] = size_px;
        let values = [
            [origin.x, origin.y, w as f32, h as f32],
            [centre.x, centre.y, ppp, s.light_unit.recip()],
            [SPOT_SIGMA_PX * ppp, HALO_SIGMA_PX * ppp, halo_step(ppp) as f32, s.gain],
            parts(s.colours[0]),
            parts(s.colours[1]),
            [s.spread, SPREAD_SIGMA_PX * ppp / halo_step(ppp) as f32, 0.0, 0.0],
        ];
        let mut uniform = [0; BEAM_BYTES as usize];
        for (to, v) in uniform.as_chunks_mut::<4>().0.iter_mut().zip(values.iter().flatten()) {
            *to = v.to_le_bytes();
        }
        queue.write_buffer(&l.uniform, 0, &uniform);
        let again = l.drawn != Some(drawn);
        if again {
            l.drawn_bytes = 0;
        }
        let new = s.bytes.get(l.drawn_bytes..).unwrap_or_default();
        let adds = again || !new.is_empty();
        if !adds {
            if s.spread > 0.0 && !l.spread_drawn {
                r.draw_spread(encoder, l);
                l.spread_drawn = true;
            }
            return Vec::new();
        }
        l.buffer.write(device, queue, new);
        let count = u32::try_from(new.len() / SEGMENT_BYTES).unwrap_or(u32::MAX);
        r.draw(encoder, l, count, if again { DARK } else { wgpu::LoadOp::Load });
        l.spread_drawn = s.spread > 0.0;
        if l.spread_drawn {
            r.draw_spread(encoder, l);
        }
        l.drawn_bytes = s.bytes.len();
        l.drawn = Some(drawn);
        drop(guard);
        let mut stats = self.0.stats.lock();
        stats.segments_drawn += u64::from(count);
        stats.redrawn += u64::from(again);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(r) = resources.get::<BeamsRenderer>() else { return };
        let s = self.0.state.lock();
        let Some(l) = &s.light else { return };
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        pass.set_pipeline(&r.show);
        pass.set_bind_group(0, r.screen.group(), &[]);
        pass.set_bind_group(1, &l.beam_group, &[]);
        pass.set_bind_group(2, &l.shown, &[]);
        pass.draw(0..6, 0..1);
    }
}
