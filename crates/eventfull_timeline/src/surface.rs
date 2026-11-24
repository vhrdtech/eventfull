//! The seam lane bodies are drawn through: a [Surface] per lane body, handed to the app's [SurfaceProvider].
//!
//! A lane's body (an event lane's glyphs, a series lane's envelopes and traces) is drawn on the GPU by the provider;
//! the widget draws the texts over it (labels, pills, cut marks) with egui's painter, after the provider's shape. A
//! frame hands the provider every visible body between [SurfaceProvider::begin] and [SurfaceProvider::finish], so it
//! can draw them all in one paint callback. Without a provider a lane shows its background and its texts.

use egui::{Painter, Rect, Shape};
use eventfull_core::TrackId;
use eventfull_view::Orientation;
use eventfull_view::events::EventLane;
use eventfull_view::series::SeriesLane;

use crate::cut::Cut;
use crate::theme::Theme;
use crate::{events, series};

/// What a lane body shows: a lane laid out by `eventfull_view`.
#[derive(Debug, Clone, Copy)]
pub enum Body<'a> {
    /// An event lane's glyphs.
    Events(&'a EventLane),
    /// A series lane's envelopes and traces.
    Series(&'a SeriesLane),
}

/// One lane body of a frame.
#[derive(Debug, Clone, Copy)]
pub struct Surface<'a> {
    /// The track it shows.
    pub track: TrackId,
    /// Where it lies on screen, in points: along the axis from the lane's start, across over the lane.
    pub rect: Rect,
    /// What of it is on screen: the lanes' area cut by the window.
    pub clip: Rect,
    /// Which way time runs.
    pub orientation: Orientation,
    /// What it shows.
    pub body: Body<'a>,
}

/// Draws lane bodies: the app's GPU renderer of them.
pub trait SurfaceProvider {
    /// Starts a frame's bodies.
    fn begin(&mut self);
    /// Takes one body of the frame, in paint order.
    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>);
    /// Ends the frame: the shape that draws every body taken, put under the lanes' texts; none draws nothing.
    fn finish(&mut self) -> Option<Shape>;
}

/// Draws one lane on its own: its body through `provider`, then its texts over it with `painter`.
///
/// Answers the labels the lane's edge cuts, for [crate::cut::show]. For a lane outside the [widget](crate::widget),
/// which hands the provider all its lanes at once.
pub fn paint_lane(painter: &Painter, provider: &mut dyn SurfaceProvider, theme: &Theme, surface: &Surface<'_>) -> Vec<Cut> {
    provider.begin();
    provider.surface(theme, surface);
    if let Some(shape) = provider.finish() {
        painter.add(shape);
    }
    let (rect, o) = (surface.rect, surface.orientation);
    match surface.body {
        Body::Events(lane) => events::paint_texts(painter, rect, o, theme, lane),
        Body::Series(lane) => {
            series::paint_over(painter, rect, o, theme, lane);
            Vec::new()
        }
    }
}
