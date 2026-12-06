//! The seam lane bodies are drawn through: a [Surface] per lane body, handed to the app's [SurfaceProvider].
//!
//! A lane's body (an event lane's glyphs, a series lane's envelopes and traces) is drawn on the GPU by the provider;
//! the widget draws the texts over it (labels, pills, cut marks) with egui's painter, after the provider's shape. A
//! frame hands the provider every visible body between [SurfaceProvider::begin] and [SurfaceProvider::finish], so it
//! can draw them all in one paint callback. Without a provider a lane shows its background and its texts.
//!
//! An overlay lane (TRK-18) hands the provider one body per layer, host first, in the same rect or in a row of it each:
//! [Surface::layer] says how each draws among the others.

use egui::{Painter, Rect, Shape};
use eventfull_core::TrackId;
use eventfull_view::Orientation;
use eventfull_view::colour::LaneHue;
use eventfull_view::events::EventLane;
use eventfull_view::frames::PictureLane;
use eventfull_view::icons::IconLane;
use eventfull_view::packets::PacketLane;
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
    /// A packet lane's rows and groups (E14).
    Packets(&'a PacketLane),
    /// An icon lane's icons (TL-162): drawn over the lane's background with egui's painter, nothing on the GPU.
    Icons(&'a IconLane),
    /// A picture lane's tiles (TL-38): the provider draws their pictures, the widget the stripes of those still
    /// decoding and the cursor's outline ([crate::pictures]).
    Pictures(&'a PictureLane),
}

/// How a lane body draws as one of an overlay lane's layers (TRK-18); the default is a lane alone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layer {
    /// Its place in the lane, 0 the host: only the host draws the lane's own lines (zero lines, the cursor's line).
    pub index: u8,
    /// Bodies drawn in the lane, the host's counted; 0 and 1 are a lane alone.
    pub count: u8,
    /// Its colours start at this category: one for each channel of the series and each event track drawn under it.
    /// Only a body without a [Self::colour] counts it.
    pub colour_from: u8,
    /// Its lane colour (TL-161): the person's choice, else its producer's hint, else its name's hue; each channel takes
    /// a hue of its own. None draws in the category palette from [Self::colour_from].
    pub colour: Option<LaneHue>,
    /// Its values at the cursor start below this many lines: the channels of the series drawn under it.
    pub lines_from: u8,
    /// Its event marks as bands across the whole lane, under a series' lines, not as glyphs; no labels.
    pub bands: bool,
}

/// The samples of a series lane from one on, while the segments to them fade in (TL-179).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fresh {
    /// The first of them, by its index in its track.
    pub from: u64,
    /// The opacity the segments to them draw at, and their rings: above 0, up to 1.
    pub alpha: f32,
}

/// The opacity of the segment to the sample `index` among `fresh`, in their order: 1 unless it fades in.
pub fn fresh_alpha(fresh: &[Fresh], index: u64) -> f32 {
    fresh.iter().rev().find(|f| f.from <= index).map_or(1.0, |f| f.alpha)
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
    /// How it draws among an overlay lane's layers.
    pub layer: Layer,
    /// A series lane's new samples fading in, by their first, in their order; none draws every segment whole (TL-179).
    pub fresh: &'a [Fresh],
    /// The items under the pointer, by ordinal from and to (exclusive): an event lane draws every other mark and label
    /// dimmed. None draws them all alike.
    pub focus: Option<(u64, u64)>,
}

/// Opacity of the veil over an event lane outside its focused mark, and of the labels of its other marks.
pub const FOCUS_DIM_ALPHA: f32 = 0.6;

/// Whether `ordinals` lie outside `focus`: their mark is drawn dimmed. Nothing is dimmed without a focus.
pub fn dimmed(focus: Option<(u64, u64)>, ordinals: &core::ops::Range<u64>) -> bool {
    focus.is_some_and(|(from, to)| ordinals.end <= from || ordinals.start >= to)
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
    paint_texts(painter, theme, surface)
}

/// Draws the texts of `surface` over its body with `painter`, as its [Layer] says; answers the labels the lane's edge
/// cuts.
pub fn paint_texts(painter: &Painter, theme: &Theme, surface: &Surface<'_>) -> Vec<Cut> {
    let (rect, o) = (surface.rect, surface.orientation);
    match surface.body {
        Body::Events(_) if surface.layer.bands => Vec::new(),
        Body::Events(lane) => events::paint_texts(painter, (rect, o), theme, lane, surface.focus),
        Body::Series(lane) => {
            series::paint_layer_over(painter, (rect, o), theme, lane, surface.layer);
            Vec::new()
        }
        Body::Packets(lane) => {
            crate::packets::paint_texts(painter, (rect, o), theme, (lane, surface.layer.colour.map(|h| h.colour)));
            Vec::new()
        }
        Body::Icons(lane) => {
            crate::icons::paint(painter, (rect, o), theme, lane, surface.layer);
            Vec::new()
        }
        Body::Pictures(lane) => {
            crate::pictures::paint_marks(&painter.with_clip_rect(surface.clip), (rect, o), theme, lane);
            Vec::new()
        }
    }
}
