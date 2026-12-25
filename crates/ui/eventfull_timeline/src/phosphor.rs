//! The hook that draws a phosphor beam's light (TL-329) and the glass over it (TL-361) on the GPU: `eventfull_gpu`'s
//! `GpuLanes` implements it.

use egui::{Color32, Rect, Shape};
use eventfull_view::xy::Beam;

/// What a provider has of a beam's light.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeamKept {
    /// All that was added.
    Whole,
    /// All that was added, much of it not drawn yet, as in a window that does not draw: add nothing more now.
    Behind,
    /// Not that of this beam in this view: it begins again.
    Lost,
}

/// One beam's light as a frame shows it.
#[derive(Debug, Clone, Copy)]
pub struct BeamFrame<'a> {
    /// The light. Its id, its version and its count of segments tell a provider whether it has all those before.
    pub beam: &'a Beam,
    /// The view on screen, the beam's points from its centre.
    pub rect: Rect,
    /// The colour of its light.
    pub colour: Color32,
    /// The colour where it is brightest.
    pub hot: Color32,
    /// How bright to show it: 1 as the beam's own exposure says, more for a brighter phosphor.
    pub exposure: f32,
    /// How much of its light spreads far around bright parts in the glass, 0 for none to 1.
    pub spread: f32,
    /// Draws the beam's way as a line this wide, in points, instead of its light: even, however often it passes.
    pub line_px: Option<f32>,
}

/// A screen's glass over everything drawn on it: the same frame draws the same picture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GlassFrame {
    /// The screen.
    pub rect: Rect,
    /// The radius of its corners in points.
    pub corner_px: f32,
    /// The part of the light its corners lose, 0 to 1; nothing at the middle.
    pub shade: f32,
    /// The colour outside the rounded corners.
    pub edge: Color32,
}

/// Draws beams: a provider keeps the light of each between frames and adds the segments of each frame to it, for a beam
/// hands them over once.
pub trait BeamProvider {
    /// What it has of the light of `beam` in the view `rect`: ask before [Beam::update], and tell the beam.
    fn kept(&self, beam: &Beam, rect: Rect) -> BeamKept;

    /// The shape that draws `frame`'s light over what is under it, added to the painter once; none for a rect without
    /// size. The provider reads the beam now, so it may change before the shape is painted.
    fn beam(&mut self, frame: &BeamFrame<'_>) -> Option<Shape>;

    /// The shape that lays `frame`'s glass over what is under it; none for a rect without size.
    fn glass(&mut self, frame: &GlassFrame) -> Option<Shape>;
}
