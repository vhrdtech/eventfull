//! The hook a painter draws turned 3D models through (TL-390): the app's GPU renderer implements [ModelProvider].
//!
//! An orientation's icon and the card over its lane ask for a model by name and turn, and take the shape that shows it.
//! The timeline has no 3D of its own: without a provider, or where it gives no shape, the three axes with a nose are
//! drawn ([paint_axes](eventfull_view::icons::paint_axes)).

use egui::{Rect, Shape};
use eventfull_core::TrackId;
use eventfull_orientation::Turn;

/// A turned model asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModelAsk<'a> {
    /// The track whose orientation it is, by which a provider may tell apart tracks of one name.
    pub track: TrackId,
    /// Its name: the track's label, with the orientation's name after a dot where the track says several. One nobody gave
    /// a model shows the provider's own.
    pub name: &'a str,
    /// From the model's axes, X its nose, Y its left side and Z its top, to the world's, whose Z is up.
    pub turn: Turn,
    /// The square on screen it is drawn in, in points.
    pub rect: Rect,
}

/// Draws turned models: the app's GPU renderer of them.
///
/// It looks from [MODEL_EYE](eventfull_view::icons::MODEL_EYE), without perspective, as the axes do.
pub trait ModelProvider {
    /// The shape that shows the model of `ask`; None where it can draw none now. What the shape shows is drawn by the next
    /// [Self::draw].
    fn model(&mut self, ask: &ModelAsk<'_>) -> Option<Shape>;

    /// Draws every model asked for since the last call, all together. Called once after the last [Self::model] of a
    /// timeline, before egui paints the frame.
    fn draw(&mut self);
}
