//! The hook that draws a phosphor beam's light on the GPU (TL-329): `eventfull_gpu`'s `GpuLanes` implements it.

use egui::{Color32, Rect, Shape};
use eventfull_view::xy::Beam;

/// One beam's light as a frame shows it.
#[derive(Debug, Clone, Copy)]
pub struct BeamFrame<'a> {
    /// The light. Its id and version tell a provider which segments it has already added.
    pub beam: &'a Beam,
    /// The view on screen, the beam's points from its centre.
    pub rect: Rect,
    /// The colour of its light.
    pub colour: Color32,
    /// The colour where it is brightest.
    pub hot: Color32,
    /// How bright to show it: 1 as the beam's own exposure says, more for a brighter phosphor.
    pub exposure: f32,
}

/// Draws beams: a provider keeps the light of each between frames and adds only the segments that are new.
pub trait BeamProvider {
    /// The shape that draws `frame`'s light over what is under it, added to the painter once; none for a rect without
    /// size. The provider reads the beam now, so it may change before the shape is painted.
    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<Shape>;
}
