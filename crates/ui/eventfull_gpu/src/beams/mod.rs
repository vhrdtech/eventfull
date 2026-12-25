//! A phosphor beam's light on the GPU (TL-329): its segments added into a float texture of the view's size, with a halo
//! blurred from it, shown through a tone curve in the beam's colours, the theme's or a tube's.
//!
//! The light of each [Beam](eventfull_view::xy::Beam) stays on the GPU between frames, and nowhere else: a frame draws the
//! beam's new segments and lets them go, so a path's length costs no memory (TL-374). A view of another size, scale or
//! place within its pixels has lost its light ([Beams::kept]), and the beam begins again. A still view draws none, only
//! shows the texture again. The light spread in a screen's glass (TL-361) is blurred once more from the halo, again only
//! when the light changed. A path too long for egui's shapes is drawn the same way as a line, even wherever it passes.

mod glass;
mod gpu;

use std::collections::HashMap;
use std::sync::Arc;

use egui::mutex::Mutex;
use egui::{Rect, Shape};
use egui_wgpu::RenderState;
use eventfull_timeline::phosphor::{BeamFrame, BeamKept, GlassFrame};
use eventfull_view::xy::Beam;
use ve_gpu::RetainedCallback;

use glass::{GlassCallback, GlassRenderer, GlassSlot};
use gpu::{BeamsRenderer, Slot, SlotCallback};

/// What the beams drew since they began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BeamStats {
    /// Segments added into a light texture, those of a beam begun again included.
    pub segments_drawn: u64,
    /// Times a light texture was begun again.
    pub redrawn: u64,
}

/// A beam's callback and the pass it was last shown in.
struct Kept {
    slot: Arc<Slot>,
    callback: RetainedCallback,
    pass: u64,
}

/// The beams shown, each with its light.
#[derive(Default)]
pub(crate) struct Beams {
    kept: HashMap<u64, Kept>,
    pass: u64,
    stats: Arc<Mutex<BeamStats>>,
    /// The glass of each screen of a pass, in the order they are drawn, and how many this pass drew.
    glasses: Vec<(Arc<GlassSlot>, RetainedCallback)>,
    glasses_used: usize,
}

impl Beams {
    pub(crate) fn new(render_state: &RenderState) -> Self {
        BeamsRenderer::install(render_state);
        GlassRenderer::install(render_state);
        Self::default()
    }

    /// Starts pass `pass`: the light of beams not shown in the pass before goes. Again in a pass does nothing.
    pub(crate) fn start_pass(&mut self, pass: u64) {
        if pass != self.pass {
            let before = self.pass;
            self.kept.retain(|_, k| k.pass == before);
            self.pass = pass;
            self.glasses.truncate(self.glasses_used);
            self.glasses_used = 0;
        }
    }

    /// What it has of `beam`'s light in `rect` at `ppp` pixels a point.
    pub(crate) fn kept(&self, beam: &Beam, rect: Rect, ppp: f32) -> BeamKept {
        self.kept.get(&beam.id()).map_or(BeamKept::Lost, |k| k.slot.kept(beam, rect, ppp))
    }

    /// The shape that shows `frame` at `ppp` pixels a point; none for a view without size.
    pub(crate) fn shape(&mut self, frame: &BeamFrame<'_>, ppp: f32) -> Option<Shape> {
        if !frame.rect.is_positive() {
            return None;
        }
        let pass = self.pass;
        let stats = &self.stats;
        let kept = self.kept.entry(frame.beam.id()).or_insert_with(|| {
            let slot = Arc::new(Slot::new(Arc::clone(stats)));
            let callback = RetainedCallback::new(SlotCallback(Arc::clone(&slot)));
            Kept { slot, callback, pass }
        });
        kept.pass = pass;
        kept.slot.take(frame, ppp);
        Some(kept.callback.shape(frame.rect))
    }

    /// The shape that lays `frame`'s glass; none for a screen without size.
    pub(crate) fn glass(&mut self, frame: &GlassFrame) -> Option<Shape> {
        if !frame.rect.is_positive() {
            return None;
        }
        if self.glasses_used == self.glasses.len() {
            let slot = Arc::new(GlassSlot::default());
            let callback = RetainedCallback::new(GlassCallback(Arc::clone(&slot)));
            self.glasses.push((slot, callback));
        }
        let (slot, callback) = self.glasses.get(self.glasses_used)?;
        self.glasses_used += 1;
        slot.take(frame);
        Some(callback.shape(frame.rect))
    }

    pub(crate) fn stats(&self) -> BeamStats {
        *self.stats.lock()
    }

    /// The beams whose light is kept.
    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }
}
