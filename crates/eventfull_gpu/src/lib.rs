//! The timeline's lane bodies drawn on the GPU: [GpuLanes], the [SurfaceProvider] that turns each lane body into
//! ve_gpu's instanced shapes and range columns and draws a frame's bodies through one egui paint callback.
//!
//! An event lane's glyphs become rects, segments, diamonds, hatches and gradients; a series lane's
//! envelopes become range columns mapped on the CPU (so a log axis maps as a linear one does), its traces segments,
//! its dashed lines dashed segments. Antialiasing is the shader's. The texts over the bodies (labels,
//! pills, counts, cuts) stay with `eventfull_timeline`'s egui painters, drawn after the bodies.
//!
//! Drawing needs eframe's wgpu renderer: [GpuLanes::new] refuses without its render state, as under glow.

mod draw;
mod events;
mod series;

use std::fmt;

use egui::{Rect, Shape};
use egui_wgpu::RenderState;
use eventfull_timeline::frame::Frame;
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use ve_gpu::Batch;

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
/// ([paint_lane](eventfull_timeline::surface::paint_lane)) each get theirs. A warm frame allocates nothing.
pub struct GpuLanes {
    ctx: egui::Context,
    batches: Vec<Batch>,
    /// Batches taken in the current pass.
    used: usize,
    pass: u64,
    /// What the bodies taken since [SurfaceProvider::begin] may draw over.
    bounds: Rect,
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
        ve_gpu::install(render_state);
        Ok(Self {
            ctx: ctx.clone(),
            batches: Vec::new(),
            used: 0,
            pass: u64::MAX,
            bounds: Rect::NOTHING,
        })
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
    let f = Frame { rect: surface.rect, o: surface.orientation, k: 1.0 };
    batch.set_clip(surface.clip);
    match surface.body {
        Body::Events(lane) => events::draw(batch, &f, theme, lane, ppp),
        Body::Series(lane) => series::draw(batch, (&f, surface.clip), theme, lane, ppp),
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
        }
        self.bounds = Rect::NOTHING;
        self.batch().clear();
    }

    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>) {
        let ppp = self.ctx.pixels_per_point();
        self.bounds = self.bounds.union(surface.clip);
        draw(self.batch(), theme, surface, ppp);
    }

    fn finish(&mut self) -> Option<Shape> {
        let bounds = self.bounds;
        let batch = self.batch();
        let shape = (!batch.is_empty()).then(|| batch.paint(bounds));
        self.used += 1;
        shape
    }
}

#[cfg(test)]
mod tests {
    use super::{GpuLanes, NoWgpu};

    /// Without a wgpu render state, as under eframe's glow renderer, there are no lanes and the error says why.
    #[test]
    fn glow_is_refused() {
        let refused = GpuLanes::new(&egui::Context::default(), None).expect_err("no render state");
        assert_eq!(refused, NoWgpu);
        assert!(refused.to_string().contains("wgpu"), "{refused}");
    }
}
