//! The timeline's lane bodies drawn on the GPU: [GpuLanes], the [SurfaceProvider] that turns each lane body into
//! ve_gpu's instanced shapes and range columns and draws a frame's bodies through one egui paint callback.
//!
//! An event lane's glyphs become rects, segments, diamonds, hatches and gradients; a series lane's
//! envelopes become range columns mapped on the CPU (so a log axis maps as a linear one does), its traces segments,
//! its dashed lines dashed segments. A packet lane's groups become bands, bars and brackets, its rows ticks, fills and
//! the selected row's outline. An overlay lane's layers (TRK-18) are more instances in the same batch: series in
//! colours past the layers under them, event tracks over a series as bands. Antialiasing is the shader's. The texts over the bodies (labels,
//! pills, counts, cuts) stay with `eventfull_timeline`'s egui painters, drawn after the bodies.
//!
//! Video frames (TL-38) are [pictures]: a frame's YUV planes uploaded as textures and turned into RGB in the shader
//! by [GpuPictures], for the frame view at the cursor and a picture lane's tiles. [GpuLanes] draws the picture lanes
//! of the widget through a [GpuPictures] of its own.
//!
//! A phosphor beam's light (TL-329) is a [BeamProvider]'s: [GpuLanes] adds its segments into a float texture and shows
//! it through a tone curve, for the XY view's path.
//!
//! An orientation's model (TL-390) is a [ModelProvider]'s: [GpuLanes] draws every icon of a frame and the card's larger one
//! with ve_view3d into textures it keeps, and an app hands in its own models by name ([GpuLanes::set_model]) or by track
//! ([GpuLanes::set_track_model]).
//!
//! Drawing needs eframe's wgpu renderer: [GpuLanes::new] and [GpuPictures::new] refuse without its render state, as
//! under glow.

mod beams;
mod draw;
mod events;
mod logic;
mod models;
mod packets;
pub mod pictures;
mod series;

use std::fmt;

use egui::{Rect, Shape, Vec2};
use egui_wgpu::RenderState;
use eventfull_core::TrackId;
use eventfull_timeline::frame::{Frame, PixelGrid};
use eventfull_timeline::models::ModelProvider;
use eventfull_timeline::phosphor::{BeamFrame, BeamKept, BeamProvider, GlassFrame};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_view::xy::Beam;
use ve_gpu::Batch;

pub use beams::BeamStats;
pub use models::{MODEL_BYTES_MAX, ModelRefused};
pub use pictures::GpuPictures;
/// A model for [GpuLanes::set_model]: `Model::new(Scene { meshes, lines })`, from triangles and edges in memory.
pub use ve_view3d::{Mesh, Model, Scene, Stats as ModelStats};

/// Why there are no lane bodies: the app runs without wgpu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoWgpu;

impl fmt::Display for NoWgpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(
            "eventfull draws its lanes with wgpu: run eframe with its wgpu renderer (eframe::Renderer::Wgpu); glow is not supported",
        )
    }
}

impl std::error::Error for NoWgpu {}

/// Draws lane bodies on the GPU: the [SurfaceProvider] of an app on eframe's wgpu renderer.
///
/// Keep one with the timeline and hand it to the widget each frame. Each [SurfaceProvider::begin] to
/// [SurfaceProvider::finish] fills a batch of its own, so lanes drawn one by one in a frame
/// ([paint_lane](eventfull_timeline::surface::paint_lane)) each get theirs. Picture lanes' bodies (TL-38) go to a
/// [GpuPictures] callback of their own beside the batch. A warm frame allocates nothing; one with pictures among its
/// bodies allocates the list of its two shapes.
pub struct GpuLanes {
    ctx: egui::Context,
    batches: Vec<Batch>,
    /// The picture lanes' pictures.
    pictures: GpuPictures,
    /// Pictures began since [SurfaceProvider::begin].
    pictured: bool,
    /// Batches taken in the current pass.
    used: usize,
    pass: u64,
    /// What the bodies taken since [SurfaceProvider::begin] may draw over.
    bounds: Rect,
    /// Whether the last [SurfaceProvider::finish] ended pictures, and its bounds: what [SurfaceProvider::moved] draws
    /// again.
    finished: (bool, Rect),
    beams: beams::Beams,
    models: models::Models,
}

impl fmt::Debug for GpuLanes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GpuLanes")
            .field("batches", &self.batches.len())
            .field("used", &self.used)
            .finish_non_exhaustive()
    }
}

impl GpuLanes {
    /// Lane bodies drawn in `ctx` through the wgpu `render_state` (eframe: `CreationContext::wgpu_render_state`), whose
    /// egui renderer it sets ve_gpu up in. Without one (the glow renderer) it refuses.
    pub fn new(ctx: &egui::Context, render_state: Option<&RenderState>) -> Result<Self, NoWgpu> {
        let render_state = render_state.ok_or(NoWgpu)?;
        ve_gpu::install(ctx, render_state);
        Ok(Self {
            ctx: ctx.clone(),
            batches: Vec::new(),
            pictures: GpuPictures::new(ctx, Some(render_state))?,
            pictured: false,
            used: 0,
            pass: u64::MAX,
            bounds: Rect::NOTHING,
            finished: (false, Rect::NOTHING),
            beams: beams::Beams::new(render_state),
            models: models::Models::new(ctx, render_state),
        })
    }

    /// What the phosphor beams drew since these lanes were made (TL-329).
    pub fn beam_stats(&self) -> BeamStats {
        self.beams.stats()
    }

    /// The phosphor beams whose light is kept on the GPU: those shown in this pass or the one before.
    pub fn beams_kept(&self) -> usize {
        self.beams.len()
    }

    /// Shows `model` for the orientation called `name` from the next frame on (TL-390); None shows the built-in shape again,
    /// as every name without a model does.
    ///
    /// `name` is the track's label, with the orientation's own name after a dot where it has one. The model's X is its nose, Y
    /// its left side and Z its top; it is drawn around the middle of its bounds, whatever its size. A model is cheap to clone and
    /// goes to a graphics device once: lanes made anew after a lost device take the same one again.
    ///
    /// # Errors
    ///
    /// The model has nothing to draw, or a mesh of it does not hold together. The name keeps what it showed.
    pub fn set_model(&mut self, name: &str, model: Option<Model>) -> Result<(), ModelRefused> {
        self.models.set(name, model)
    }

    /// [Self::set_model] for one track, by its id: tracks of one label can show different models.
    ///
    /// A track's own model is shown for it before the one of its name. None takes it back, and the track shows its name's
    /// again. The track is the one of the lane, whose orientation may read parts from other tracks. A model whose axes differ
    /// from the thing's (X its nose, Y its left side, Z its top) is turned by the host beforehand.
    ///
    /// # Errors
    ///
    /// The model has nothing to draw, or a mesh of it does not hold together. The track keeps what it showed.
    pub fn set_track_model(&mut self, track: TrackId, model: Option<Model>) -> Result<(), ModelRefused> {
        self.models.set_track(track, model)
    }

    /// What the models drew and uploaded since these lanes were made (TL-390).
    pub fn model_stats(&self) -> ModelStats {
        self.models.stats()
    }

    /// The bytes the models' kept pictures take on the GPU, [MODEL_BYTES_MAX] at most.
    pub fn model_bytes(&self) -> u64 {
        self.models.bytes()
    }

    fn batch(&mut self) -> &mut Batch {
        if self.used == self.batches.len() {
            self.batches.push(Batch::new());
        }
        self.batches.get_mut(self.used).expect("a batch for each one taken")
    }
}

/// Draws `surface` into `batch` at `ppp` pixels a point, clipped to the surface's clip.
fn draw(batch: &mut Batch, theme: &Theme, surface: &Surface<'_>, ppp: f32) {
    let f = Frame {
        rect: surface.rect,
        o: surface.orientation,
        k: 1.0,
        pixels: PixelGrid::POINTS,
    };
    batch.set_clip(surface.clip);
    match surface.body {
        Body::Events(lane) if surface.layer.bands => events::bands(batch, &f, theme, lane, (surface.layer, surface.filter)),
        Body::Events(lane) => events::draw(
            batch,
            &f,
            theme,
            (lane, (surface.focus, surface.highlight, surface.filter), surface.layer.colour.map(|h| h.colour)),
            ppp,
        ),
        Body::Series(lane) => series::draw(batch, (&f, surface.clip), theme, (lane, surface.layer), ppp),
        Body::Packets(lane) => packets::draw(batch, &f, theme, (lane, surface.layer.colour.map(|h| h.colour), surface.filter), ppp),
        Body::Logic(lane) => logic::draw(batch, &f, theme, (lane, surface.layer.colour.map(|h| h.colour)), ppp),
        // icons are drawn by their renderers through egui's painter (TL-162), turned models among them as textures of
        // [models::Models] (TL-390), a heat map as egui's texture (TL-223);
        // pictures are textures of their own, drawn by GpuPictures (TL-38)
        Body::Icons(_) | Body::Pictures(_) | Body::Heatmap(_) => {}
    }
}

/// The shape instances `surface` draws at `pixels_per_point`, its series envelopes' columns aside: what a body costs
/// the GPU, counted on the CPU alone.
pub fn instances(theme: &Theme, surface: &Surface<'_>, pixels_per_point: f32) -> usize {
    Instances::default().fill(theme, surface, pixels_per_point)
}

/// A lane body's instances built on the CPU alone, without a device: what [GpuLanes] does each frame before the
/// upload, for counts and benchmarks. Kept, it allocates nothing once warm.
#[derive(Debug, Default)]
pub struct Instances {
    batch: Batch,
}

impl Instances {
    /// Builds `surface`'s instances at `pixels_per_point` in place of the last ones; the shape instances, its series
    /// envelopes' columns aside.
    pub fn fill(&mut self, theme: &Theme, surface: &Surface<'_>, pixels_per_point: f32) -> usize {
        self.batch.clear();
        draw(&mut self.batch, theme, surface, pixels_per_point);
        self.batch.shape_count()
    }
}

impl SurfaceProvider for GpuLanes {
    fn begin(&mut self) {
        let pass = self.ctx.cumulative_pass_nr();
        if pass != self.pass {
            (self.pass, self.used) = (pass, 0);
            self.beams.start_pass(pass);
        }
        self.bounds = Rect::NOTHING;
        self.pictured = false;
        self.batch().clear();
    }

    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>) {
        let _marked = logweaver_marks::span!(Level::Debug, "gpu.lane.fill", body: str plain = surface.body.name());
        if let Body::Pictures(lane) = surface.body {
            if !self.pictured {
                self.pictures.begin();
                self.pictured = true;
            }
            let f = Frame {
                rect: surface.rect,
                o: surface.orientation,
                k: 1.0,
                pixels: PixelGrid::POINTS,
            };
            pictures::draw_tiles(&mut self.pictures, &f, surface.clip, lane);
            return;
        }
        let ppp = self.ctx.pixels_per_point();
        self.bounds = self.bounds.union(surface.clip);
        draw(self.batch(), theme, surface, ppp);
    }

    fn finish(&mut self) -> Option<Shape> {
        let bounds = self.bounds;
        let batch = self.batch();
        let shape = (!batch.is_empty()).then(|| batch.paint(bounds));
        self.used += 1;
        let pictures = if self.pictured { self.pictures.finish() } else { None };
        self.finished = (self.pictured, bounds);
        self.pictured = false;
        both(shape, pictures)
    }

    fn moved(&mut self, offset: Vec2) -> Option<Shape> {
        let (pictured, bounds) = self.finished;
        // the batch finish ended: the same upload, drawn again moved
        let batch = self.batches.get_mut(self.used.checked_sub(1)?)?;
        let shape = (!batch.is_empty()).then(|| batch.paint_moved(bounds.translate(offset), offset));
        let pictures = if pictured { self.pictures.moved(offset) } else { None };
        both(shape, pictures)
    }

    fn models(&mut self) -> Option<&mut dyn ModelProvider> {
        Some(&mut self.models)
    }
}

impl BeamProvider for GpuLanes {
    fn kept(&self, beam: &Beam, rect: Rect) -> BeamKept {
        self.beams.kept(beam, rect, self.ctx.pixels_per_point())
    }

    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<Shape> {
        let _marked = logweaver_marks::span!(Level::Debug, "gpu.beam.fill");
        self.beams.start_pass(self.ctx.cumulative_pass_nr());
        self.beams.shape(frame, self.ctx.pixels_per_point())
    }

    fn glass(&mut self, frame: &GlassFrame) -> Option<Shape> {
        self.beams.start_pass(self.ctx.cumulative_pass_nr());
        self.beams.glass(frame)
    }
}

/// The lanes' shape and the pictures' over them, either or none.
fn both(lanes: Option<Shape>, pictures: Option<Shape>) -> Option<Shape> {
    match (lanes, pictures) {
        (Some(lanes), Some(pictures)) => Some(Shape::Vec(vec![lanes, pictures])),
        (lanes, pictures) => lanes.or(pictures),
    }
}

/// They go with the timeline they draw for to a window on another thread; there they serve the renderer they were made
/// with alone, so a window with a renderer of its own takes new ones (TL-362).
// not in a browser page: its one thread owns the handles of WebGPU and WebGL2
#[cfg(not(target_arch = "wasm32"))]
const _: () = {
    const fn sendable<T: Send>() {}
    sendable::<GpuLanes>();
    sendable::<GpuPictures>();
};

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};
    use eventfull_core::TrackId;
    use eventfull_time::Tick;
    use eventfull_timeline::frame::{Frame, PixelGrid};
    use eventfull_timeline::surface::Spotlight;
    use eventfull_timeline::surface::{Body, Layer, Surface};
    use eventfull_timeline::theme::Theme;
    use eventfull_view::Orientation;
    use eventfull_view::events::{EventLane, Focus, Glyph, Mark, RowMark, Severity};
    use eventfull_view::series::{Lane, SeriesLane, Zero};

    use super::{GpuLanes, NoWgpu, instances};

    fn mark(along0: f64, along1: f64) -> Mark {
        Mark {
            along0,
            along1,
            reach: (along0, along1),
            start: Tick(0),
            end: Tick(1),
            ordinals: 0..1,
            count: 1,
            flags: 0,
            flags_known: true,
            unread: 0,
            unknown: false,
            severity: Severity::Normal,
            category: None,
            glyph: Glyph::Span,
            band: (5.0, 55.0),
            row: 0,
        }
    }

    fn surface<'a>(body: Body<'a>, layer: Layer, kept: &'a eventfull_timeline::kept::Kept) -> Surface<'a> {
        let rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(400.0, 60.0));
        Surface {
            track: eventfull_store::LaneTrack::of(TrackId(1)),
            rect,
            clip: rect,
            orientation: Orientation::Horizontal,
            body,
            layer,
            focus: None,
            highlight: None,
            filter: None,
            kept,
        }
    }

    /// An event layer over a series draws one band a mark across the whole lane, an instant a point wide (TRK-18).
    #[test]
    fn an_event_layer_over_a_series_draws_a_band_a_mark() {
        let kept = eventfull_timeline::kept::Kept::default();
        let mut lane = EventLane::default();
        lane.marks.extend([mark(10.0, 40.0), mark(100.0, 100.0), mark(200.0, 260.0)]);
        lane.errors_from = lane.marks.len();
        let bands = Layer {
            index: 1,
            count: 2,
            colour_from: 1,
            lines_from: 1,
            bands: true,
            colour: None,
            heat_map: None,
        };
        assert_eq!(instances(&Theme::LIGHT, &surface(Body::Events(&lane), bands, &kept), 1.0), 3);
    }

    /// A focus veils the lane outside its mark: a rect each side of it along and across, none for a focus on no mark
    /// of the lane.
    #[test]
    fn a_focus_veils_the_lane_outside_its_mark() {
        let kept = eventfull_timeline::kept::Kept::default();
        let mut lane = EventLane::default();
        lane.marks.extend([mark(10.0, 40.0), mark(100.0, 120.0), mark(200.0, 260.0)]);
        for (k, m) in lane.marks.iter_mut().enumerate() {
            let k = k as u64;
            m.ordinals = k..k + 1;
        }
        lane.errors_from = lane.marks.len();
        let plain = instances(&Theme::LIGHT, &surface(Body::Events(&lane), Layer::default(), &kept), 1.0);
        let focused = |focus| {
            let s = Surface { focus, ..surface(Body::Events(&lane), Layer::default(), &kept) };
            instances(&Theme::LIGHT, &s, 1.0)
        };
        assert_eq!(focused(Some(Spotlight::full(Focus::beam(&(1..2))))), plain + 4, "a veil each side");
        assert_eq!(focused(Some(Spotlight::full(Focus::beam(&(7..9))))), plain, "nothing in focus, no veil");
    }

    /// A highlight outlines each mark holding one of its items, one rect a mark, and nothing in a lane without them
    /// (AX-2).
    #[test]
    fn a_highlight_outlines_the_marks_holding_its_items() {
        let kept = eventfull_timeline::kept::Kept::default();
        let mut lane = EventLane::default();
        lane.marks.extend([mark(10.0, 40.0), mark(100.0, 120.0), mark(200.0, 260.0)]);
        for (k, m) in lane.marks.iter_mut().enumerate() {
            let k = 10 * k as u64;
            m.ordinals = k..k + 10;
        }
        lane.errors_from = lane.marks.len();
        let plain = instances(&Theme::LIGHT, &surface(Body::Events(&lane), Layer::default(), &kept), 1.0);
        let run = eventfull_core::RunId { record: [1; 16], nonce: 0 };
        let marked = |ordinals: Vec<u64>| {
            let h = eventfull_view::Highlight::new((run, TrackId(1)), ordinals);
            let s = Surface {
                highlight: Some(&h),
                ..surface(Body::Events(&lane), Layer::default(), &kept)
            };
            instances(&Theme::LIGHT, &s, 1.0)
        };
        assert_eq!(marked(vec![3, 25, 27]), plain + 2, "the first and third marks");
        assert_eq!(marked(vec![12]), plain + 1);
        assert_eq!(marked(vec![30, 99]), plain, "no mark holds them");
    }

    /// In a lane in rows, an item picked alone lights its own mark only; the beam over the same item also lights a
    /// group in another row that holds its ordinal, so the veil leaves both rows open (TL-206).
    #[test]
    fn an_item_picked_alone_veils_the_group_beside_it() {
        let kept = eventfull_timeline::kept::Kept::default();
        let mut lane = EventLane::default();
        let row = |r: u16| {
            let o = f64::from(r) * 30.0;
            RowMark {
                across: (o, o + 30.0),
                band: (o + 5.0, o + 25.0),
                rows: r..r + 1,
                head: None,
            }
        };
        lane.rows.extend([row(0), row(1)]);
        let group = Mark {
            ordinals: 0..10,
            count: 10,
            band: (35.0, 55.0),
            row: 1,
            ..mark(10.0, 40.0)
        };
        let item = Mark { ordinals: 5..6, band: (5.0, 25.0), ..mark(100.0, 160.0) };
        lane.marks.extend([item, group]);
        lane.errors_from = lane.marks.len();
        let s = surface(Body::Events(&lane), Layer::default(), &kept);
        let f = Frame {
            rect: s.rect,
            o: s.orientation,
            k: 1.0,
            pixels: PixelGrid::POINTS,
        };
        let lit = |focus| crate::events::lit(&f, &Theme::LIGHT, &lane, Some(Spotlight::full(focus))).expect("a mark lit");
        let beam = lit(Focus::beam(&(5..6)));
        assert_eq!((beam.along, beam.across), ((10.0, 160.0), (5.0, 55.0)), "the beam lights both rows");
        let alone = lit(Focus { alone: true, ..Focus::beam(&(5..6)) });
        assert_eq!((alone.along, alone.across), ((100.0, 160.0), (5.0, 25.0)), "the item alone, its own glyph only");
    }

    /// Only the host of an overlay lane draws its zero line: a layer on the same range would draw it again.
    #[test]
    fn a_layer_leaves_the_zero_line_to_its_host() {
        let kept = eventfull_timeline::kept::Kept::default();
        let mut lane = SeriesLane::default();
        lane.lanes.push(Lane {
            across0: 0.0,
            across1: 60.0,
            channels: 0..1,
            name: None,
            ticks: 0..0,
            zero: Some(Zero::At(30.0)),
        });
        let host = instances(&Theme::LIGHT, &surface(Body::Series(&lane), Layer::default(), &kept), 1.0);
        let over = Layer {
            index: 1,
            count: 2,
            colour_from: 1,
            lines_from: 1,
            bands: false,
            colour: None,
            heat_map: None,
        };
        let layer = instances(&Theme::LIGHT, &surface(Body::Series(&lane), over, &kept), 1.0);
        assert_eq!((host, layer), (1, 0), "the zero line, drawn once");
    }

    /// Without a wgpu render state, as under eframe's glow renderer, there are no lanes and the error says why.
    #[test]
    fn glow_is_refused() {
        let refused = GpuLanes::new(&egui::Context::default(), None).expect_err("no render state");
        assert_eq!(refused, NoWgpu);
        assert!(refused.to_string().contains("wgpu"), "{refused}");
    }
}
