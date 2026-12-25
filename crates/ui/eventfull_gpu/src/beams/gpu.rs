//! The GPU side of [Beams](super::Beams): the pipelines, and each beam's textures and the segments drawn into them.
//!
//! A half float texture blends but keeps 11 bits: past some 2000 strokes over a pixel the next adds nothing. So segments
//! are blended [BATCH_SEGMENTS_MAX] at a time into a batch, and each batch is added into a texture of whole floats, which
//! holds millions of strokes a pixel (TL-374). That one cannot blend: two of them take turns, one read, one written.

use std::ops::Range;
use std::sync::Arc;

use egui::mutex::Mutex;
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor, wgpu};
use eventfull_timeline::phosphor::{BeamFrame, BeamKept};
use eventfull_timeline::xy::LIT_SAMPLES_MAX;
use eventfull_view::xy::{Beam, BeamSegment, SPOT_SIGMA_PX};
use ve_gpu::{COMMON_WGSL, GrowBuffer, ScreenUniform, Target};

use super::BeamStats;

const BEAMS_WGSL: &str = include_str!("beams.wgsl");
/// Light is added in half floats: every wgpu backend blends them, and few blend whole ones.
const LIGHT_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R16Float;
/// What light is summed in where the adapter draws into it, else in [LIGHT_FORMAT].
const SUM_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// The most segments blended before they are added into the sum: fewer than half a float's steps can lie on a pixel twice.
const BATCH_SEGMENTS_MAX: usize = 1 << 15;
/// Segments not drawn yet after which a beam gets no more: a window that does not draw keeps this much, 12 MB.
const PENDING_SEGMENTS_MAX: usize = 2 * LIT_SAMPLES_MAX;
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

/// Where a beam is drawn, in pixels: its light holds for this place alone.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    size_px: [u32; 2],
    /// The view's centre from its corner.
    centre_px: [f32; 2],
    ppp: f32,
}

impl Place {
    /// The place of a view in `rect` at `ppp` pixels a point, and its corner.
    fn of(rect: egui::Rect, ppp: f32) -> (Self, egui::Vec2) {
        let origin = (rect.min.to_vec2() * ppp).round();
        let size = (rect.max.to_vec2() * ppp).round() - origin;
        let centre = rect.center().to_vec2() * ppp - origin;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a view's size, held to a texture's by its maker"
        )]
        let size_px = [size.x, size.y].map(|v| v.max(1.0) as u32);
        (Self { size_px, centre_px: [centre.x, centre.y], ppp }, origin)
    }
}

/// One beam: what it is to show, filled on the CPU, and its light on the GPU.
struct BeamState {
    /// The segments not drawn yet, as the vertex buffer takes them.
    pending: Vec<u8>,
    version: Option<u64>,
    /// The segments taken since the version began.
    taken: u64,
    /// How far the light taken has faded since then, in decay times.
    faded: f64,
    /// What the light on the GPU is still to be multiplied by.
    fade: f32,
    /// The version began again since the last draw: the light on the GPU is another's.
    is_fresh: bool,
    /// Segments were missed, or the light is of another place: it has to begin again.
    is_lost: bool,
    place: Option<Place>,
    rect: egui::Rect,
    light_unit: f32,
    gain: f32,
    spread: f32,
    line_px: Option<f32>,
    colours: [egui::Color32; 2],
    light: Option<Light>,
}

/// A beam's textures and buffers.
struct Light {
    size_px: [u32; 2],
    ppp: f32,
    is_line: bool,
    /// The segments blended since the last batch was added; all of a line's.
    batch: wgpu::TextureView,
    /// The light, in the one at [Self::now], the other to write the next sum to.
    sums: [wgpu::TextureView; 2],
    now: usize,
    halo_x: wgpu::TextureView,
    halo: wgpu::TextureView,
    spread_x: wgpu::TextureView,
    spread: wgpu::TextureView,
    uniform: wgpu::Buffer,
    beam_group: wgpu::BindGroup,
    /// Each sum with the batch, to add the two, to blur the sum and to show a line.
    summed: [wgpu::BindGroup; 2],
    /// What the later blurs read: the halo's first pass, the halo, the spread's first pass.
    sources: [wgpu::BindGroup; 3],
    /// Each sum with its halo and its spread, to show.
    shown: [wgpu::BindGroup; 2],
    buffer: GrowBuffer,
    /// The unit the halo was blurred in.
    halo_unit: f32,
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
            pending: Vec::new(),
            version: None,
            taken: 0,
            faded: 0.0,
            fade: 1.0,
            is_fresh: true,
            is_lost: false,
            place: None,
            rect: egui::Rect::NOTHING,
            light_unit: 1.0,
            gain: 0.0,
            spread: 0.0,
            line_px: None,
            colours: [egui::Color32::TRANSPARENT; 2],
            light: None,
        });
        Self { state, stats }
    }

    /// What it has of `beam` in `rect` at `ppp` pixels a point.
    pub(super) fn kept(&self, beam: &Beam, rect: egui::Rect, ppp: f32) -> BeamKept {
        let s = self.state.lock();
        let is_whole = s.version == Some(beam.version()) && s.taken == beam.added() && !s.is_lost;
        if !is_whole || s.place != Some(Place::of(rect, ppp).0) {
            return BeamKept::Lost;
        }
        if s.pending.len() / SEGMENT_BYTES >= PENDING_SEGMENTS_MAX {
            return BeamKept::Behind;
        }
        BeamKept::Whole
    }

    /// Takes `frame`'s look and its beam's new segments, at `ppp` pixels a point.
    pub(super) fn take(&self, frame: &BeamFrame<'_>, ppp: f32) {
        let mut guard = self.state.lock();
        let s = &mut *guard;
        let beam = frame.beam;
        if s.version != Some(beam.version()) {
            s.version = Some(beam.version());
            s.pending.clear();
            (s.taken, s.faded, s.fade, s.is_fresh, s.is_lost) = (0, 0.0, 1.0, true, false);
            s.place = Some(Place::of(frame.rect, ppp).0);
        }
        if s.faded != beam.faded() {
            let left = (s.faded - beam.faded()).exp() as f32;
            fade_pending(&mut s.pending, left);
            s.fade *= left;
            s.faded = beam.faded();
        }
        // shown twice, the segments of a frame are taken once
        if s.taken != beam.added() {
            s.pending.extend(beam.segments().iter().flat_map(segment_bytes));
            s.taken += beam.segments().len() as u64;
            s.is_lost |= s.taken != beam.added();
        }
        s.rect = frame.rect;
        s.light_unit = beam.light_unit();
        s.gain = beam.gain() * frame.exposure;
        s.spread = frame.spread.clamp(0.0, 1.0);
        s.line_px = frame.line_px;
        s.colours = [frame.colour, frame.hot];
    }
}

/// Multiplies the light of the segments in `pending` by `left`.
fn fade_pending(pending: &mut [u8], left: f32) {
    for segment in pending.as_chunks_mut::<SEGMENT_BYTES>().0 {
        for light in segment.as_chunks_mut::<4>().0.iter_mut().skip(4) {
            *light = (f32::from_le_bytes(*light) * left).to_le_bytes();
        }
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
    sum_format: wgpu::TextureFormat,
    segments: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    add: wgpu::RenderPipeline,
    fade_add: wgpu::RenderPipeline,
    halo_x: wgpu::RenderPipeline,
    halo_y: wgpu::RenderPipeline,
    spread_x: wgpu::RenderPipeline,
    spread_y: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    show_line: wgpu::RenderPipeline,
}

impl BeamsRenderer {
    pub(super) fn install(render_state: &egui_wgpu::RenderState) {
        let target = Target::new(render_state.target_format);
        let mut renderer = render_state.renderer.write();
        if renderer.callback_resources.get::<Self>().is_some_and(|r| r.target == target) {
            return;
        }
        let usages = render_state.adapter.get_texture_format_features(SUM_FORMAT).allowed_usages;
        let is_drawn = usages.contains(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING);
        let sum_format = if is_drawn { SUM_FORMAT } else { LIGHT_FORMAT };
        let r = Self::new(&render_state.device, target, sum_format);
        renderer.callback_resources.insert(r);
    }

    fn new(device: &wgpu::Device, target: Target, sum_format: wgpu::TextureFormat) -> Self {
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
        let texture = |binding, filterable| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let source_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("eventfull beam light"),
            entries: &[
                // whole floats are read texel by texel
                texture(0, false),
                texture(1, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                texture(3, true),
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
        let into = |format, blend| wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::RED };
        let into_light = |operation: Option<wgpu::BlendOperation>| {
            let blend = operation.map(|operation| {
                let part = wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::One,
                    operation,
                };
                wgpu::BlendState { color: part, alpha: part }
            });
            into(LIGHT_FORMAT, blend)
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
        let strokes = |fragment| Stage {
            layout: &adding,
            vertex: "vs_segment",
            fragment,
            buffers: &segment_buffer,
        };
        Self {
            sum_format,
            segments: pipeline(&strokes("fs_segment"), into_light(Some(wgpu::BlendOperation::Add))),
            line: pipeline(&strokes("fs_line"), into_light(Some(wgpu::BlendOperation::Max))),
            add: pipeline(&reads("vs_whole", "fs_add"), into(sum_format, None)),
            fade_add: pipeline(&reads("vs_whole", "fs_fade_add"), into(sum_format, None)),
            halo_x: pipeline(&reads("vs_whole", "fs_halo_x"), into_light(None)),
            halo_y: pipeline(&reads("vs_whole", "fs_halo_y"), into_light(None)),
            spread_x: pipeline(&reads("vs_whole", "fs_spread_x"), into_light(None)),
            spread_y: pipeline(&reads("vs_whole", "fs_spread_y"), into_light(None)),
            show: pipeline(&reads("vs_show", "fs_show"), target.color_target()),
            show_line: pipeline(&reads("vs_show", "fs_show_line"), target.color_target()),
            target,
            screen,
            beam_layout,
            source_layout,
            sampler,
        }
    }

    /// Empty textures for a view of `size_px` pixels at `ppp` a point; a line needs the batch alone.
    fn light(&self, device: &wgpu::Device, (size_px, ppp): ([u32; 2], f32), is_line: bool) -> Light {
        let [w, h] = size_px;
        let step = halo_step(ppp);
        let texture = |format: wgpu::TextureFormat, w: u32, h: u32| {
            device
                .create_texture(&wgpu::TextureDescriptor {
                    label: Some("eventfull beam light"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                    view_formats: &[],
                })
                .create_view(&wgpu::TextureViewDescriptor::default())
        };
        let batch = texture(LIGHT_FORMAT, w, h);
        let [w, h] = if is_line { [1, 1] } else { [w, h] };
        let sums = [(); 2].map(|()| texture(self.sum_format, w, h));
        let half = |w, h| texture(LIGHT_FORMAT, w, h);
        let halo_x = half(w.div_ceil(step), h);
        let halo = half(w.div_ceil(step), h.div_ceil(step));
        let wide = step * SPREAD_STEP;
        let spread_x = half(w.div_ceil(wide), h.div_ceil(step));
        let spread = half(w.div_ceil(wide), h.div_ceil(wide));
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
        let [first, second] = &sums;
        Light {
            size_px,
            ppp,
            is_line,
            summed: [first, second].map(|sum| source([sum, &batch, &batch])),
            sources: [&halo_x, &halo, &spread_x].map(|t| source([t; 3])),
            shown: [first, second].map(|sum| source([sum, &halo, &spread])),
            batch,
            sums,
            now: 0,
            halo_x,
            halo,
            spread_x,
            spread,
            uniform,
            beam_group,
            buffer: GrowBuffer::new(device, "eventfull beam segments", wgpu::BufferUsages::VERTEX),
            halo_unit: 0.0,
            spread_drawn: false,
        }
    }

    /// Blends segments `range` of `l`'s buffer into its batch through `pipeline`, over what is there or over darkness.
    fn blend(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        l: &Light,
        (pipeline, range): (&wgpu::RenderPipeline, Range<u32>),
        over: wgpu::LoadOp<wgpu::Color>,
    ) {
        let mut pass = begin(encoder, &l.batch, over);
        if !range.is_empty() {
            pass.set_bind_group(0, self.screen.group(), &[]);
            pass.set_bind_group(1, &l.beam_group, &[]);
            pass.set_pipeline(pipeline);
            pass.set_vertex_buffer(0, l.buffer.buffer().slice(..));
            pass.draw(0..6, range);
        }
    }

    /// Adds `count` segments of `l`'s buffer to its light, over what is there faded, or over darkness when it `is_fresh`.
    fn add_light(&self, encoder: &mut wgpu::CommandEncoder, l: &mut Light, count: u32, is_fresh: bool) {
        if is_fresh && let Some(sum) = l.sums.get(l.now) {
            drop(begin(encoder, sum, DARK));
        }
        #[expect(clippy::cast_possible_truncation, reason = "a small constant")]
        let batch = BATCH_SEGMENTS_MAX as u32;
        // light that only fades is written anew once too
        for k in 0..count.div_ceil(batch).max(1) {
            self.blend(encoder, l, (&self.segments, k * batch..count.min((k + 1) * batch)), DARK);
            let add = if k == 0 { &self.fade_add } else { &self.add };
            let next = 1 - l.now;
            if let (Some(into), Some(from)) = (l.sums.get(next), l.summed.get(l.now)) {
                self.whole(encoder, l, (into, add, from));
            }
            l.now = next;
        }
    }

    /// Blurs `l`'s light into its halo.
    fn draw_halo(&self, encoder: &mut wgpu::CommandEncoder, l: &Light) {
        let ([from_x, ..], Some(from_light)) = (&l.sources, l.summed.get(l.now)) else {
            return;
        };
        self.whole(encoder, l, (&l.halo_x, &self.halo_x, from_light));
        self.whole(encoder, l, (&l.halo, &self.halo_y, from_x));
    }

    /// Blurs `l`'s halo into the light spread in the glass.
    fn draw_spread(&self, encoder: &mut wgpu::CommandEncoder, l: &Light) {
        let [_, from_halo, from_x] = &l.sources;
        self.whole(encoder, l, (&l.spread_x, &self.spread_x, from_halo));
        self.whole(encoder, l, (&l.spread, &self.spread_y, from_x));
    }

    /// Fills a texture of `l` through a pipeline, from a source.
    fn whole(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        l: &Light,
        (into, pipeline, source): (&wgpu::TextureView, &wgpu::RenderPipeline, &wgpu::BindGroup),
    ) {
        let mut pass = begin(encoder, into, DARK);
        pass.set_bind_group(0, self.screen.group(), &[]);
        pass.set_bind_group(1, &l.beam_group, &[]);
        pass.set_bind_group(2, source, &[]);
        pass.set_pipeline(pipeline);
        pass.draw(0..3, 0..1);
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
        if s.version.is_none() {
            return Vec::new();
        }
        let ppp = screen.pixels_per_point;
        let (place, origin) = Place::of(s.rect, ppp);
        let side_max = device.limits().max_texture_dimension_2d;
        let size_px = place.size_px.map(|v| v.min(side_max));
        let is_line = s.line_px.is_some();
        r.screen.write(queue, screen, r.target.is_linear());
        if s.light.as_ref().is_none_or(|l| (l.size_px, l.ppp, l.is_line) != (size_px, ppp, is_line)) {
            // light drawn before went with its textures
            s.is_lost |= !s.is_fresh;
            s.light = Some(r.light(device, (size_px, ppp), is_line));
            s.is_fresh = true;
        }
        let Some(l) = &mut s.light else { return Vec::new() };
        let [w, h] = size_px;
        let [x, y] = place.centre_px;
        let values = [
            [origin.x, origin.y, w as f32, h as f32],
            [x, y, ppp, s.light_unit.recip()],
            [SPOT_SIGMA_PX * ppp, HALO_SIGMA_PX * ppp, halo_step(ppp) as f32, s.gain],
            parts(s.colours[0]),
            parts(s.colours[1]),
            [
                s.spread,
                SPREAD_SIGMA_PX * ppp / halo_step(ppp) as f32,
                s.fade,
                s.line_px.unwrap_or(0.0) * ppp / 2.0,
            ],
        ];
        let mut uniform = [0; BEAM_BYTES as usize];
        for (to, v) in uniform.as_chunks_mut::<4>().0.iter_mut().zip(values.iter().flatten()) {
            *to = v.to_le_bytes();
        }
        queue.write_buffer(&l.uniform, 0, &uniform);
        let count = u32::try_from(s.pending.len() / SEGMENT_BYTES).unwrap_or(u32::MAX);
        let again = std::mem::take(&mut s.is_fresh);
        let is_changed = again || count > 0 || s.fade != 1.0;
        if is_changed {
            l.buffer.write(device, queue, &s.pending);
            s.pending.clear();
            s.fade = 1.0;
        }
        if is_line {
            if is_changed {
                r.blend(encoder, l, (&r.line, 0..count), if again { DARK } else { wgpu::LoadOp::Load });
            }
        } else {
            if is_changed {
                r.add_light(encoder, l, count, again);
            }
            if is_changed || l.halo_unit != s.light_unit {
                r.draw_halo(encoder, l);
                (l.halo_unit, l.spread_drawn) = (s.light_unit, false);
            }
            if s.spread > 0.0 && !l.spread_drawn {
                r.draw_spread(encoder, l);
                l.spread_drawn = true;
            }
        }
        drop(guard);
        if is_changed {
            let mut stats = self.0.stats.lock();
            stats.segments_drawn += u64::from(count);
            stats.redrawn += u64::from(again);
        }
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        let Some(r) = resources.get::<BeamsRenderer>() else { return };
        let s = self.0.state.lock();
        let Some(l) = &s.light else { return };
        let [w, h] = info.screen_size_px;
        pass.set_viewport(0.0, 0.0, w as f32, h as f32, 0.0, 1.0);
        let (pipeline, group) = if l.is_line {
            (&r.show_line, &l.summed)
        } else {
            (&r.show, &l.shown)
        };
        let Some(group) = group.get(l.now) else { return };
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, r.screen.group(), &[]);
        pass.set_bind_group(1, &l.beam_group, &[]);
        pass.set_bind_group(2, group, &[]);
        pass.draw(0..6, 0..1);
    }
}
