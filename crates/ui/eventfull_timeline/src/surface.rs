//! The seam lane bodies are drawn through: a [Surface] per lane body, handed to the app's [SurfaceProvider].
//!
//! A lane's body (an event lane's glyphs, a series lane's envelopes and traces) is drawn on the GPU by the provider;
//! the widget draws the texts over it (labels, pills, cut marks) with egui's painter, after the provider's shape. A
//! frame hands the provider every visible body between [SurfaceProvider::begin] and [SurfaceProvider::finish], so it
//! can draw them all in one paint callback. Without a provider a lane shows its background and its texts.
//!
//! An overlay lane (TRK-18) hands the provider one body per layer, host first, in the same rect or in a row of it each:
//! [Surface::layer] says how each draws among the others.

use egui::{Painter, Rect, Shape, Vec2};
use eventfull_signal_view::LogicLane;
use eventfull_store::LaneTrack;
use eventfull_view::colour::LaneHue;
use eventfull_view::events::{EventLane, Focus};
use eventfull_view::filter::Shading;
use eventfull_view::frames::PictureLane;
use eventfull_view::heatmap::{ColourMap, HeatmapLane};
use eventfull_view::icons::IconLane;
use eventfull_view::packets::PacketLane;
use eventfull_view::series::SeriesLane;
use eventfull_view::tape::TapeEnds;
use eventfull_view::unrecorded::UnrecordedMark;
use eventfull_view::{Highlight, Orientation};

use crate::cut::Cut;
use crate::kept::Kept;
use crate::models::ModelProvider;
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
    /// An icon lane's icons (TL-162): drawn over the lane's background with egui's painter, turned models by the provider's
    /// [models](SurfaceProvider::models), nothing in its own shape.
    Icons(&'a IconLane),
    /// A picture lane's tiles (TL-38): the provider draws their pictures, the widget the stripes of those still
    /// decoding and the cursor's outline ([crate::pictures]).
    Pictures(&'a PictureLane),
    /// A heat-map lane's raster (TL-223): drawn over the lane's background with egui's painter as a texture, nothing
    /// on the GPU.
    Heatmap(&'a HeatmapLane),
    /// A signal lane's levels and buses (TL-394).
    Logic(&'a LogicLane),
}

impl Body<'_> {
    /// What it is, in a word: a mark's field.
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Events(_) => "events",
            Self::Series(_) => "series",
            Self::Packets(_) => "packets",
            Self::Icons(_) => "icons",
            Self::Pictures(_) => "pictures",
            Self::Heatmap(_) => "heatmap",
            Self::Logic(_) => "logic",
        }
    }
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
    /// The colour map a heat-map body draws with, as the lane's settings choose it (TL-258); none takes the theme's.
    pub heat_map: Option<ColourMap>,
}

/// One lane body of a frame.
#[derive(Debug, Clone, Copy)]
pub struct Surface<'a> {
    /// The track it shows.
    pub track: LaneTrack,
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
    /// The items pointed at: an event lane draws the marks and labels it does not light dimmed, as strongly as it says
    /// (TL-206). None draws them all alike.
    pub focus: Option<Spotlight>,
    /// Items of its track marked in every linked view, such as a histogram's selected bins (AX-2): an event lane
    /// outlines the marks holding any of them. The widget passes it only to the lane of the highlight's track.
    pub highlight: Option<&'a Highlight>,
    /// What its filter says of the body as it is laid out (TL-387): what does not match is dimmed, whatever is lit,
    /// highlighted or selected. None draws all as it is.
    pub filter: Option<&'a Shading>,
    /// What the timeline drawing it keeps between frames for its lanes' painters: one per timeline.
    pub kept: &'a Kept,
}

/// What an event lane lights, and how strongly it dims the rest (TL-206).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spotlight {
    /// The items lit.
    pub on: Focus,
    /// The part of a wide group at the pointer, in points along the lane: it alone is lit in full, the rest of the group
    /// dimmed a little (TL-55). None lights all of [Self::on] alike.
    pub torch: Option<(f64, f64)>,
    /// How far the rest is dimmed: 0 not at all, 1 by [FOCUS_DIM_ALPHA]. Between them while the dimming comes or goes.
    pub strength: f32,
}

impl Spotlight {
    /// `on` lit and the rest dimmed in full.
    pub const fn full(on: Focus) -> Self {
        Self { on, torch: None, strength: 1.0 }
    }

    /// Opacity of the veil over what it does not light.
    pub fn dim_alpha(self) -> f32 {
        FOCUS_DIM_ALPHA * self.strength
    }

    /// Opacity of the veil over what it lights beside the torch.
    pub fn torch_dim_alpha(self) -> f32 {
        TORCH_DIM_ALPHA * self.strength
    }
}

/// Opacity of the veil over an event lane outside its focused mark at full strength; the labels of its other marks
/// lose as much.
pub const FOCUS_DIM_ALPHA: f32 = 0.6;

/// Opacity of the veil over a wide group beside its part at the pointer, at full strength: it stays readable.
pub const TORCH_DIM_ALPHA: f32 = 0.3;

/// Whether `focus` leaves the mark of `ordinals` unlit: it is drawn dimmed. Nothing is dimmed without a focus.
pub fn dimmed(focus: Option<Spotlight>, ordinals: &core::ops::Range<u64>) -> bool {
    focus.is_some_and(|f| !f.on.lights(ordinals))
}

/// Whether `highlight` marks any of the items `ordinals`: their mark is outlined.
pub fn highlighted(highlight: Option<&Highlight>, ordinals: &core::ops::Range<u64>) -> bool {
    highlight.is_some_and(|h| h.holds_any(ordinals))
}

/// Draws lane bodies: the app's GPU renderer of them.
pub trait SurfaceProvider {
    /// Starts a frame's bodies.
    fn begin(&mut self);
    /// Takes one body of the frame, in paint order.
    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>);
    /// Ends the frame: the shape that draws every body taken, put under the lanes' texts; none draws nothing.
    fn finish(&mut self) -> Option<Shape>;
    /// After [Self::finish]: the shape that draws the same bodies again, moved by `offset` points, whole pixels; none
    /// draws nothing. A sweep draws its two parts so (TL-197), each clipped to its stretch.
    fn moved(&mut self, offset: Vec2) -> Option<Shape>;
    /// What draws turned 3D models (TL-390); none draws their axes.
    fn models(&mut self) -> Option<&mut dyn ModelProvider> {
        None
    }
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
    let cuts = paint_texts_in(painter, theme, surface, (None, &mut Beside::default()), provider.models());
    if let Some(models) = provider.models() {
        models.draw();
    }
    cuts
}

/// Draws the texts of `surface` over its body with `painter`, as its [Layer] says; answers the labels the lane's edge
/// cuts. Turned models show as their axes: [paint_lane] draws them through its provider.
pub fn paint_texts(painter: &Painter, theme: &Theme, surface: &Surface<'_>) -> Vec<Cut> {
    paint_texts_in(painter, theme, surface, (None, &mut Beside::default()), None)
}

/// What else a lane writes over its body: the bands no run recorded, named over its rows (TL-277), and the texts drawn
/// so far, which the names keep clear of.
#[derive(Debug, Default)]
pub(crate) struct Beside<'a> {
    pub(crate) bands: &'a [UnrecordedMark],
    pub(crate) taken: Vec<Rect>,
}

/// [paint_texts] with an event lane's labels and a series lane's marks of zero held inside the project's torn
/// `ends` (TL-311), each text whole beside the lane's bands, and turned models drawn by `models`, whose
/// [draw](ModelProvider::draw) the caller calls once after the frame's last.
pub(crate) fn paint_texts_in(
    painter: &Painter,
    theme: &Theme,
    surface: &Surface<'_>,
    (ends, beside): (Option<&TapeEnds>, &mut Beside<'_>),
    models: Option<&mut dyn ModelProvider>,
) -> Vec<Cut> {
    let _marked = logweaver_marks::span!(Level::Debug, "timeline.lane.texts", body: str plain = surface.body.name());
    let (rect, o) = (surface.rect, surface.orientation);
    match surface.body {
        Body::Events(_) if surface.layer.bands => Vec::new(),
        Body::Events(lane) => {
            beside.taken.extend(events::label_rects((rect, o), lane));
            events::paint_texts_in(painter, (rect, o), theme, lane, (surface.focus, ends, surface.filter))
        }
        Body::Series(lane) => {
            crate::filter::veil(painter, surface, theme);
            series::paint_layer_beside(painter, (rect, o), theme, lane, (surface.layer, surface.kept, beside));
            if surface.layer.index == 0 {
                crate::zero::paint(painter, (rect, o), theme, lane, ends);
            }
            Vec::new()
        }
        Body::Packets(lane) => {
            crate::packets::paint_texts(painter, (rect, o), theme, (lane, surface.layer.colour.map(|h| h.colour), surface.filter));
            Vec::new()
        }
        Body::Icons(lane) => {
            let models = models.map(|m| (surface.track.track, m as &mut dyn ModelProvider));
            crate::icons::paint_with(painter, (rect, o), theme, (lane, surface.layer), models);
            crate::filter::veil(painter, surface, theme);
            crate::filter::veil_icons(painter, surface, theme, lane);
            Vec::new()
        }
        Body::Pictures(lane) => {
            crate::pictures::paint_marks(&painter.with_clip_rect(surface.clip), (rect, o), theme, lane);
            crate::filter::veil(painter, surface, theme);
            Vec::new()
        }
        Body::Heatmap(lane) => {
            let map = surface.layer.heat_map.unwrap_or(theme.colors.heat_map);
            crate::heatmap::paint(&painter.with_clip_rect(surface.clip), (rect, o), (theme, map), lane, (surface.kept, surface.track));
            crate::filter::veil(painter, surface, theme);
            Vec::new()
        }
        Body::Logic(lane) => {
            crate::logic::paint_texts(&painter.with_clip_rect(surface.clip), (rect, o), theme, lane);
            crate::filter::veil(painter, surface, theme);
            Vec::new()
        }
    }
}
