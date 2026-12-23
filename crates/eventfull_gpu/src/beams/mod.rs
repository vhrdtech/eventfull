//! A phosphor beam's light on the GPU (TL-329): its segments added into a float texture of the view's size, with a halo
//! blurred from it, shown through a tone curve in the beam's colours, the theme's or a tube's.
//!
//! The light of each [Beam](eventfull_view::xy::Beam) stays on the GPU between frames. While the beam only adds
//! segments, a frame draws the new ones; a beam begun again, or a view of another size, scale or place within its
//! pixels, draws them all. A still view draws none, only shows the texture again.

mod gpu;

use std::collections::HashMap;
use std::sync::Arc;

use egui::Shape;
use egui::mutex::Mutex;
use egui_wgpu::RenderState;
use eventfull_timeline::phosphor::BeamFrame;
use ve_gpu::RetainedCallback;

use gpu::{BeamsRenderer, Slot, SlotCallback};

/// What the beams drew since they began.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BeamStats {
    /// Segments added into a light texture, those drawn again included.
    pub segments_drawn: u64,
    /// Times a light texture was drawn again whole.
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
}

impl Beams {
    pub(crate) fn new(render_state: &RenderState) -> Self {
        BeamsRenderer::install(render_state);
        Self::default()
    }

    /// Starts pass `pass`: the light of beams not shown in the pass before goes. Again in a pass does nothing.
    pub(crate) fn start_pass(&mut self, pass: u64) {
        if pass != self.pass {
            let before = self.pass;
            self.kept.retain(|_, k| k.pass == before);
            self.pass = pass;
        }
    }

    /// The shape that shows `frame`; none for a view without size.
    pub(crate) fn shape(&mut self, frame: &BeamFrame<'_>) -> Option<Shape> {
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
        kept.slot.take(frame);
        Some(kept.callback.shape(frame.rect))
    }

    pub(crate) fn stats(&self) -> BeamStats {
        *self.stats.lock()
    }

    /// The beams whose light is kept.
    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }
}
