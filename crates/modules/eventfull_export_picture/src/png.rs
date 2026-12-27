//! PNG: a view drawn off screen, read back and compressed.

use std::collections::VecDeque;
use std::io::Write;
use std::ops::ControlFlow;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::task::{Poll, Waker};
use std::time::Duration;

use ::png::text_metadata::ITXtChunk;
use ::png::{BitDepth, ColorType, Encoder, EncodingError, PixelDimensions, SrgbRenderingIntent, Unit};
use egui::epaint::ClippedShape;
use egui::epaint::text::{FontDefinitions, TextWrapping};
use egui::mutex::RwLock;
use egui::text::LayoutJob;
use egui::{
    Align2, Color32, Context, FullOutput, Pos2, RawInput, Rect, Shape, TextFormat, TextStyle, TextureId, Theme, Ui, UiBuilder, ViewportId,
    ViewportInfo, vec2,
};
use egui_wgpu::{RenderState, Renderer, RendererOptions, ScreenDescriptor, wgpu};
use eventfull_export_host::{ExportError, Pace, Progress, to_file};

use crate::{PIXEL_BYTES, PictureError, PictureFact, PictureSize};

/// The most passes a view is given to load what it shows; at 60 frames a second, 30 seconds.
pub const LAYOUT_PASSES_MAX: u32 = 1_800;

/// The passes a view gets at least: egui measures a widget in the first and places it in the next.
const LAYOUT_PASSES_MIN: u32 = 3;

/// The most lines of the text below the view.
const CAPTION_ROWS_MAX: usize = 3;

/// The room around the text below the view, in points.
const CAPTION_MARGIN: f32 = 4.0;

/// The rows written between two questions whether to go on.
const PACE_ROWS: u32 = 64;

/// The longest keyword of a text chunk (PNG, section 11.3.3).
const KEYWORD_BYTES_MAX: usize = 79;

/// The pixels of a metre at one pixel to a point: a point is 1/96 inch, as in SVG and CSS.
const PIXELS_PER_METRE: f32 = 96.0 / 0.0254;

/// The colours are values of sRGB already, so nothing converts them on the way to the file.
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Whether a view has everything it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readiness {
    /// It shows all of it.
    Ready,
    /// It still loads or computes: it is asked again at the next frame.
    Waiting,
}

/// A view as egui painted it.
#[derive(Debug)]
pub struct Painted {
    /// Its shapes, from the lowest to the highest.
    pub shapes: Vec<ClippedShape>,
    /// The colour below them.
    pub ground: Color32,
}

/// Lays a view out without a window and draws it.
///
/// It has an egui context and a renderer of its own, so neither the layout nor the textures of the window change. It
/// shares the GPU device with the window. A view that draws through the GPU sets its renderer up in the [RenderState]
/// that [Offscreen::layout] hands it, not in the window's.
pub struct Offscreen {
    ctx: Context,
    state: RenderState,
    size: PictureSize,
    caption: String,
    passes: u32,
    /// The passes the picture gets at least.
    passes_min: u32,
    /// The textures egui freed with the last pass: its shapes may still show them.
    freed: Vec<TextureId>,
}

impl Offscreen {
    /// A place to lay out a view at `size`, with the fonts and styles of `app`, in `theme` or as `app` shows it.
    /// `caption` stands below the view, such as where it is from.
    ///
    /// # Errors
    ///
    /// When the GPU of `state` does not take a picture of this size.
    ///
    /// # Panics
    ///
    /// When `app` has not run a pass yet: it has no fonts then.
    pub fn new(app: &Context, state: &RenderState, size: PictureSize, theme: Option<Theme>, caption: String) -> Result<Self, PictureError> {
        size.fits(&state.device.limits())?;
        let ctx = Context::default();
        ctx.set_fonts(app.fonts(|fonts| fonts.definitions().clone()));
        for theme in [Theme::Dark, Theme::Light] {
            ctx.set_style_of(theme, app.style_of(theme));
        }
        ctx.set_theme(theme.unwrap_or_else(|| app.theme()));
        // The picture shows where things end, not how they get there.
        ctx.all_styles_mut(|style| style.animation_time = 0.0);
        let options = RendererOptions { dithering: false, ..RendererOptions::default() };
        let mut state = state.clone();
        state.renderer = Arc::new(RwLock::new(Renderer::new(&state.device, FORMAT, options)));
        state.target_format = FORMAT;
        Ok(Self {
            ctx,
            state,
            size,
            caption,
            passes: 0,
            passes_min: LAYOUT_PASSES_MIN,
            freed: Vec::new(),
        })
    }

    /// The context the view is laid out in, to set up what the app keeps in its own, such as its colours.
    pub fn context(&self) -> &Context {
        &self.ctx
    }

    /// What the view draws through the GPU with.
    pub fn render_state(&self) -> &RenderState {
        &self.state
    }

    /// The size of the picture.
    pub fn size(&self) -> PictureSize {
        self.size
    }

    /// The fonts the view is laid out with.
    ///
    /// # Panics
    ///
    /// Before the first [Offscreen::layout].
    pub fn fonts(&self) -> FontDefinitions {
        self.ctx.fonts(|fonts| fonts.definitions().clone())
    }

    /// Goes on to the next frame of a film of the view: [Offscreen::layout] gives shapes again, and the frame has
    /// [LAYOUT_PASSES_MAX] passes of its own. What the view keeps in its context stays.
    pub fn next_frame(&mut self) {
        self.passes = 0;
        // its widgets have their places from the frame before
        self.passes_min = 1;
    }

    /// Runs one pass of the view at `time` of the app: call it once a frame until it gives the shapes.
    ///
    /// # Errors
    ///
    /// When the view is not ready after [LAYOUT_PASSES_MAX] passes.
    pub fn layout(
        &mut self,
        time: Duration,
        draw: &mut dyn FnMut(&mut Ui, &RenderState) -> Readiness,
    ) -> Result<Option<Painted>, PictureError> {
        if self.passes >= LAYOUT_PASSES_MAX {
            return Err(PictureError::NotReady);
        }
        self.passes += 1;
        let viewport = ViewportInfo {
            native_pixels_per_point: Some(self.size.scale()),
            ..ViewportInfo::default()
        };
        let input = RawInput {
            viewports: std::iter::once((ViewportId::ROOT, viewport)).collect(),
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size.points())),
            max_texture_side: Some(self.state.device.limits().max_texture_dimension_2d as usize),
            time: Some(time.as_secs_f64()),
            focused: false,
            ..RawInput::default()
        };
        let mut readiness = Readiness::Waiting;
        let output = self.ctx.run_ui(input, |ui| {
            let body = caption(ui, &self.caption);
            ui.scope_builder(UiBuilder::new().max_rect(body), |ui| {
                ui.set_clip_rect(body);
                readiness = draw(ui, &self.state);
            });
        });
        let shapes = self.take_textures(output);
        if readiness == Readiness::Waiting || self.passes < self.passes_min {
            self.prepare(shapes);
            return Ok(None);
        }
        Ok(Some(Painted { shapes, ground: self.ctx.global_style().visuals.panel_fill }))
    }

    /// Lets what a pass that is not the last draws through the GPU get ready there, as a frame of a window does: a light
    /// lit over many passes comes to an end only so. Nothing is painted.
    fn prepare(&self, mut shapes: Vec<ClippedShape>) {
        shapes.retain(|clipped| matches!(clipped.shape, Shape::Callback(_)));
        if shapes.is_empty() {
            return;
        }
        let RenderState { device, queue, renderer, .. } = &self.state;
        // An error outside of a scope ends the app. What fails here fails the drawing of the last pass too, which tells it.
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let screen = ScreenDescriptor {
            size_in_pixels: self.size.pixels(),
            pixels_per_point: self.size.scale(),
        };
        let jobs = self.ctx.tessellate(shapes, self.size.scale());
        let mut commands = renderer.write().update_buffers(device, queue, &mut encoder, &jobs, &screen);
        commands.push(encoder.finish());
        queue.submit(commands);
        drop((validation.pop(), memory.pop()));
    }

    /// Hands the textures of a pass to the renderer and gives its shapes.
    fn take_textures(&mut self, output: FullOutput) -> Vec<ClippedShape> {
        let FullOutput { mut textures_delta, shapes, .. } = output;
        let mut renderer = self.state.renderer.write();
        for id in self.freed.drain(..) {
            renderer.free_texture(&id);
        }
        let set: Vec<_> = textures_delta.set.drain().collect();
        for (id, images) in set {
            for image in images {
                renderer.update_texture(&self.state.device, &self.state.queue, id, &image);
            }
        }
        self.freed.extend(textures_delta.free.drain());
        shapes
    }

    /// Draws `shapes` of the last pass over `ground`, or over nothing, and starts to read the picture back.
    pub fn render(&self, shapes: Vec<ClippedShape>, ground: Color32) -> Readback {
        self.render_on(None, shapes, ground)
    }

    /// Draws a frame of a film as [Offscreen::render] does, on what an earlier frame of `ring` was drawn on.
    ///
    /// # Errors
    ///
    /// Gives `shapes` back when the ring has no room: take a frame out first.
    pub fn render_into(&self, ring: &mut FrameRing, shapes: Vec<ClippedShape>, ground: Color32) -> Result<(), Vec<ClippedShape>> {
        if !ring.has_room() {
            return Err(shapes);
        }
        let surface = ring.free.pop().filter(|surface| surface.size == self.size.pixels());
        ring.waiting.push_back(self.render_on(surface, shapes, ground));
        Ok(())
    }

    /// Draws on `surface`, or on a new one.
    fn render_on(&self, surface: Option<Surface>, shapes: Vec<ClippedShape>, ground: Color32) -> Readback {
        let RenderState { device, queue, renderer, .. } = &self.state;
        let memory = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let surface = surface.unwrap_or_else(|| Surface::new(device, self.size));
        let Surface { texture, buffer, size: [width, height], row_bytes } = &surface;
        let extent = texture.size();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let screen = ScreenDescriptor {
            size_in_pixels: [*width, *height],
            pixels_per_point: self.size.scale(),
        };
        let jobs = self.ctx.tessellate(shapes, self.size.scale());
        let mut renderer = renderer.write();
        let mut commands = renderer.update_buffers(device, queue, &mut encoder, &jobs, &screen);
        {
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("eventfull_export_picture"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(cleared(ground)),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    ..Default::default()
                })
                .forget_lifetime();
            renderer.render(&mut pass, &jobs, &screen);
        }
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(*row_bytes), rows_per_image: None };
        encoder.copy_texture_to_buffer(texture.as_image_copy(), wgpu::TexelCopyBufferInfo { buffer, layout }, extent);
        commands.push(encoder.finish());
        queue.submit(commands);
        // Within the error scopes too: an error outside of them ends the app.
        let (sender, mapped) = sync_channel(1);
        // A readback that was dropped has nobody who waits.
        buffer.map_async(wgpu::MapMode::Read, .., move |answer| drop(sender.send(answer)));
        let failures: Vec<Failure> = vec![Box::pin(validation.pop()), Box::pin(memory.pop())];
        Readback { device: device.clone(), surface, mapped, failures }
    }
}

/// What a picture is drawn on, and the memory it is read back from.
struct Surface {
    texture: wgpu::Texture,
    buffer: wgpu::Buffer,
    size: [u32; 2],
    row_bytes: u32,
}

impl Surface {
    fn new(device: &wgpu::Device, size: PictureSize) -> Self {
        let [width, height] = size.pixels();
        let row_bytes = size.row_bytes();
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("eventfull_export_picture"),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("eventfull_export_picture"),
            size: u64::from(row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { texture, buffer, size: [width, height], row_bytes }
    }
}

/// The most frames of a film on their way from the GPU at once: enough that it never waits for the reader.
pub const RING_FRAMES_MAX: usize = 3;

/// The frames of a film on their way from the GPU, the oldest first.
///
/// A frame is drawn where an earlier one was, once that is read: a film takes no new memory of the GPU for each frame.
#[derive(Default)]
pub struct FrameRing {
    waiting: VecDeque<Readback>,
    free: Vec<Surface>,
}

impl FrameRing {
    /// A ring without frames.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether [Offscreen::render_into] takes a frame.
    pub fn has_room(&self) -> bool {
        self.waiting.len() < RING_FRAMES_MAX
    }

    /// Whether no frame is on its way.
    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Hands the oldest frame to `read` and gives what that gives; `None` while it is on its way. It never waits.
    ///
    /// # Errors
    ///
    /// When the GPU did not draw the frame or does not give it back. That frame is gone.
    pub fn take<T>(&mut self, read: impl FnOnce(&Pixels) -> T) -> Result<Option<T>, PictureError> {
        let Some(oldest) = self.waiting.front_mut() else {
            return Ok(None);
        };
        let answer = match oldest.poll() {
            Ok(None) => return Ok(None),
            Ok(Some(pixels)) => Ok(Some(read(&pixels))),
            Err(error) => Err(error),
        };
        if let Some(read) = self.waiting.pop_front()
            && answer.is_ok()
        {
            read.surface.buffer.unmap();
            self.free.push(read.surface);
        }
        answer
    }

    /// Lets the GPU go on for at most `patience`, or until what it was given is done: a thread of its own calls it when
    /// [FrameRing::take] gave nothing. Never on the thread of a window.
    ///
    /// # Errors
    ///
    /// When the GPU is gone.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn wait(&self, patience: Duration) -> Result<(), PictureError> {
        let Some(oldest) = self.waiting.front() else {
            return Ok(());
        };
        let patience = wgpu::PollType::Wait { submission_index: None, timeout: Some(patience) };
        match oldest.device.poll(patience) {
            Ok(_) | Err(wgpu::PollError::Timeout) => Ok(()),
            Err(error) => Err(PictureError::Poll(error)),
        }
    }
}

/// Paints the text below the view; gives the room left for the view.
fn caption(ui: &Ui, text: &str) -> Rect {
    let page = ui.max_rect();
    if text.is_empty() {
        return page;
    }
    let format = TextFormat::simple(TextStyle::Small.resolve(ui.style()), ui.visuals().weak_text_color());
    let mut job = LayoutJob::single_section(text.to_owned(), format);
    let width = (page.width() - 2.0 * CAPTION_MARGIN).max(0.0);
    job.wrap = TextWrapping {
        max_width: width,
        max_rows: CAPTION_ROWS_MAX,
        break_anywhere: false,
        ..TextWrapping::default()
    };
    let galley = ui.painter().layout_job(job);
    let height = galley.size().y + 2.0 * CAPTION_MARGIN;
    let place = Align2::LEFT_BOTTOM.align_size_within_rect(galley.size(), page.shrink(CAPTION_MARGIN));
    ui.painter().galley(place.min, galley, ui.visuals().weak_text_color());
    let size = vec2(page.width(), (page.height() - height).max(0.0));
    Rect::from_min_size(page.min, size)
}

/// `ground` as the GPU clears to it: the values of [FORMAT] are those of the colour, premultiplied.
fn cleared(ground: Color32) -> wgpu::Color {
    let [r, g, b, a] = ground.to_array().map(|part| f64::from(part) / 255.0);
    wgpu::Color { r, g, b, a }
}

/// What an error scope answers. The view may go to a window on another thread meanwhile, but not on the web, whose GPU
/// answers on its own thread alone.
#[cfg(not(target_arch = "wasm32"))]
type Failure = Pin<Box<dyn Future<Output = Option<wgpu::Error>> + Send>>;
#[cfg(target_arch = "wasm32")]
type Failure = Pin<Box<dyn Future<Output = Option<wgpu::Error>>>>;

/// A picture on its way from the GPU.
pub struct Readback {
    device: wgpu::Device,
    surface: Surface,
    mapped: Receiver<Result<(), wgpu::BufferAsyncError>>,
    /// The errors of the drawing that did not answer yet.
    failures: Vec<Failure>,
}

impl Readback {
    /// Gives the picture once it is there: call it once a frame. It never waits.
    ///
    /// # Errors
    ///
    /// When the GPU did not draw the picture or does not give it back.
    pub fn poll(&mut self) -> Result<Option<Pixels>, PictureError> {
        self.device.poll(wgpu::PollType::Poll).map_err(PictureError::Poll)?;
        let mut waker = std::task::Context::from_waker(Waker::noop());
        let mut failed = None;
        self.failures.retain_mut(|failure| match failure.as_mut().poll(&mut waker) {
            Poll::Ready(error) => {
                // The later one: too little memory is the cause of what is invalid after it.
                failed = error.or(failed.take());
                false
            }
            Poll::Pending => true,
        });
        if let Some(error) = failed {
            return Err(PictureError::Draw(error));
        }
        if !self.failures.is_empty() {
            return Ok(None);
        }
        match self.mapped.try_recv() {
            Ok(answer) => answer.map_err(PictureError::Read)?,
            Err(TryRecvError::Empty) => return Ok(None),
            Err(TryRecvError::Disconnected) => return Err(PictureError::Lost),
        }
        let view = self.surface.buffer.get_mapped_range(..).map_err(PictureError::Reach)?;
        Ok(Some(Pixels {
            size: self.surface.size,
            row_bytes: self.surface.row_bytes as usize,
            bytes: Bytes::Mapped(view),
        }))
    }
}

/// The bytes of a picture: where the GPU put them, so nothing copies them on the window's thread, or in memory.
enum Bytes {
    Mapped(wgpu::BufferView),
    Held(Vec<u8>),
}

/// A drawn picture: rows of RGBA from the top, 8 bits a channel, the colour premultiplied.
pub struct Pixels {
    size: [u32; 2],
    row_bytes: usize,
    bytes: Bytes,
}

impl Pixels {
    /// A picture of `size` from its bytes, row by row without gaps; `None` where they are not as many as it takes.
    pub fn from_premultiplied(size: [u32; 2], bytes: Vec<u8>) -> Option<Self> {
        let [width, height] = size;
        let row_bytes = (width as usize).checked_mul(PIXEL_BYTES as usize)?;
        let whole = row_bytes > 0 && row_bytes.checked_mul(height as usize)? == bytes.len();
        whole.then_some(Self { size, row_bytes, bytes: Bytes::Held(bytes) })
    }

    /// The width and the height.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// A copy of it as egui draws images, such as for a preview.
    pub fn image(&self) -> egui::ColorImage {
        let [width, height] = self.size.map(|side| side as usize);
        let bytes: Vec<u8> = self.rows().flatten().copied().collect();
        egui::ColorImage::from_rgba_premultiplied([width, height], &bytes)
    }

    /// Puts its rows into `into` without gaps, in place of what is there: RGBA from the top, as a film takes them.
    pub fn copy_to(&self, into: &mut Vec<u8>) {
        into.clear();
        self.rows().for_each(|row| into.extend_from_slice(row));
    }

    /// The rows from the top, each as long as the picture is wide.
    fn rows(&self) -> impl Iterator<Item = &[u8]> {
        let [width, height] = self.size;
        let bytes: &[u8] = match &self.bytes {
            Bytes::Mapped(view) => view,
            Bytes::Held(bytes) => bytes,
        };
        let row = width as usize * PIXEL_BYTES as usize;
        bytes
            .chunks_exact(self.row_bytes)
            .take(height as usize)
            .map(move |padded| padded.get(..row).unwrap_or(padded))
    }

    /// The part of `size` from `min`, cut to the picture; `None` where nothing is left.
    pub(crate) fn part(&self, min: [u32; 2], size: [u32; 2]) -> Option<Self> {
        let ([left, top], [width, height]) = (min, size);
        let width = width.min(self.size.first()?.saturating_sub(left));
        let from = left as usize * PIXEL_BYTES as usize;
        let bytes = width as usize * PIXEL_BYTES as usize;
        let rows = self.rows().skip(top as usize).take(height as usize);
        let cut: Vec<&[u8]> = rows.filter_map(|row| row.get(from..from + bytes)).collect();
        let height = u32::try_from(cut.len()).ok()?;
        Self::from_premultiplied([width, height], cut.concat()).filter(|_| height > 0)
    }
}

/// Writes `pixels` as a PNG at `path`, on a thread that may wait. The file appears once it is whole.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it; else what failed.
pub fn save_png(path: &Path, pixels: &Pixels, scale: f32, facts: &[PictureFact], pace: Pace<'_>) -> Result<(), ExportError> {
    to_file(path, pace, |mut out| {
        write_png(&mut out, pixels, scale, facts, pace)?;
        Ok(out.flush()?)
    })
}

/// Writes `pixels` as a PNG with `facts` as text chunks and the size `scale` gives it.
///
/// # Errors
///
/// [ExportError::Stopped] when `pace` stopped it; else what failed.
pub fn write_png(out: impl Write, pixels: &Pixels, scale: f32, facts: &[PictureFact], pace: Pace<'_>) -> Result<(), ExportError> {
    let [width, height] = pixels.size();
    let mut encoder = Encoder::new(out, width, height);
    encoder.set_color(ColorType::Rgba);
    encoder.set_depth(BitDepth::Eight);
    // Section 11.3.2.5: the values are sRGB.
    encoder.set_source_srgb(SrgbRenderingIntent::Perceptual);
    // Section 11.3.4.3: how large the picture is on paper.
    let per_metre = (scale * PIXELS_PER_METRE).round() as u32;
    encoder.set_pixel_dims(Some(PixelDimensions { xppu: per_metre, yppu: per_metre, unit: Unit::Meter }));
    let mut writer = encoder.write_header().map_err(failed)?;
    for fact in facts {
        writer.write_text_chunk(&text_chunk(fact)).map_err(failed)?;
    }
    let mut stream = writer.stream_writer().map_err(failed)?;
    let mut line = Vec::with_capacity(width as usize * PIXEL_BYTES as usize);
    for (at, row) in (0u32..).zip(pixels.rows()) {
        if at % PACE_ROWS == 0 {
            go_on(pace, u64::from(at), u64::from(height))?;
        }
        line.clear();
        for pixel in row.as_chunks::<4>().0 {
            line.extend(unmultiplied(*pixel));
        }
        stream.write_all(&line)?;
    }
    stream.finish().map_err(failed)?;
    writer.finish().map_err(failed)
}

/// Asks whether to go on after `rows` of `total`.
pub(crate) fn go_on(pace: Pace<'_>, rows: u64, total: u64) -> Result<(), ExportError> {
    match pace(Progress { rows, total: Some(total), end_permille: None }) {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(ExportError::Stopped),
    }
}

fn failed(error: EncodingError) -> ExportError {
    ExportError::Write(match error {
        EncodingError::IoError(error) => error,
        other => std::io::Error::other(other),
    })
}

/// A PNG holds colours that are not premultiplied (section 6.2).
fn unmultiplied(pixel: [u8; 4]) -> [u8; 4] {
    let [r, g, b, a] = pixel;
    match a {
        // Most pixels, and nothing to work out.
        255 => pixel,
        // Light without cover, which PNG cannot hold: the same colour laid over is closest.
        0 => match r.max(g).max(b) {
            0 => pixel,
            most => {
                let full = |part: u8| (u32::from(part) * 255 / u32::from(most)) as u8;
                [full(r), full(g), full(b), most]
            }
        },
        _ => {
            let whole = u32::from(a);
            let full = |part: u8| ((u32::from(part) * 255 + whole / 2) / whole).min(255) as u8;
            [full(r), full(g), full(b), a]
        }
    }
}

/// `fact` as an `iTXt` chunk (section 11.3.3.4). Its keyword takes Latin-1 only, so a name that does not fit stands
/// whole in the translated keyword.
fn text_chunk(fact: &PictureFact) -> ITXtChunk {
    let clean = |text: &str| text.replace('\0', "\u{fffd}");
    let keyword = keyword(&fact.name);
    let mut chunk = ITXtChunk::new(keyword.as_str(), clean(&fact.value));
    if keyword != fact.name {
        chunk.translated_keyword = clean(&fact.name);
    }
    chunk
}

/// `name` as a keyword: printable Latin-1, 1 to 79 characters, no space at an end and no two in a row (section 11.3.3.1).
fn keyword(name: &str) -> String {
    let allowed = |c: char| matches!(c, '!'..='~' | '\u{a1}'..='\u{ff}');
    let kept: String = name
        .chars()
        .map(|c| {
            if allowed(c) {
                c
            } else if c.is_whitespace() {
                ' '
            } else {
                '?'
            }
        })
        .collect();
    let spaced = kept.split(' ').filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    let cut: String = spaced.chars().take(KEYWORD_BYTES_MAX).collect();
    match cut.trim_end() {
        "" => "Comment".to_owned(),
        keyword => keyword.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keyword_is_what_a_png_takes() {
        assert_eq!(keyword("Track"), "Track");
        assert_eq!(keyword("  two   words\n"), "two words", "spaces are single and never at an end");
        assert_eq!(keyword("Größe → Ω"), "Größe ? ?", "Latin-1 stays, the rest is marked");
        assert_eq!(keyword(""), "Comment", "a keyword is never empty");
        let long = format!("{} {}", "a".repeat(78), "b".repeat(20));
        assert_eq!(keyword(&long), "a".repeat(78), "the cut leaves no space at the end");
    }

    #[test]
    fn colours_are_given_back_without_their_alpha() {
        assert_eq!(unmultiplied([10, 20, 30, 255]), [10, 20, 30, 255]);
        assert_eq!(unmultiplied([64, 32, 0, 128]), [128, 64, 0, 128]);
        assert_eq!(unmultiplied([0, 0, 0, 0]), [0, 0, 0, 0]);
        assert_eq!(unmultiplied([0, 100, 50, 0]), [0, 255, 127, 100], "added light becomes a colour laid over");
    }

    #[test]
    fn a_part_is_cut_to_the_picture() {
        let bytes: Vec<u8> = (0..3 * 2 * 4).collect();
        let pixels = Pixels::from_premultiplied([3, 2], bytes).expect("six pixels");
        let part = pixels.part([1, 1], [9, 9]).expect("two pixels are left");
        assert_eq!(part.size(), [2, 1]);
        assert_eq!(part.rows().collect::<Vec<_>>(), [&[16, 17, 18, 19, 20, 21, 22, 23][..]]);
        assert!(pixels.part([3, 0], [1, 1]).is_none(), "beside the picture is nothing");
    }
}
