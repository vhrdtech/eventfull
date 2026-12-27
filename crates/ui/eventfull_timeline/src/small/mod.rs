//! One lane as a small widget (TL-377): a measured value over time in a panel, drawn as the timeline draws it.
//!
//! A [SmallLane] has no ruler and no head. It names itself to accessibility, always shows the lowest and highest value of
//! those it shows with their unit, and has the value and its time under the pointer in a card. The host keeps a
//! [LaneReader] per store for all its lanes, gives what a person may choose as an [Offer], and
//! carries out and keeps what the [answer](SmallLaneAnswer) says they [chose](Chosen).

mod answer;
mod choice;

pub use answer::{Extremes, LanePoint, LaneState, SmallLaneAnswer};
pub use choice::{Choice, Chosen, Offer, Scale, Span, SpanOffer};

use egui::{Color32, Sense, Ui, Vec2, WidgetInfo, WidgetType, vec2};
use eventfull_store::LaneTrack;

use crate::lane::LaneReader;
use crate::surface::SurfaceProvider;
use crate::theme::Theme;

/// The size of a lane whose host gives none, in points.
pub const SIZE_DEFAULT: Vec2 = vec2(236.0, 40.0);

/// What a small lane draws: a track, or one number of its items.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneSource {
    /// The track.
    pub track: LaneTrack,
    /// Where the number is in an item, as [FieldFacts::path](eventfull_store::FieldFacts::path) has it; none draws the track
    /// as its lane on the timeline.
    pub field: Option<String>,
}

/// One lane outside the timeline, made anew each frame.
#[expect(dead_code, reason = "TL-377: the layout and the drawing read what the host sets")]
#[must_use = "a lane draws nothing until it is shown"]
pub struct SmallLane<'a> {
    source: &'a LaneSource,
    name: &'a str,
    span: Span,
    scale: Scale,
    limit: Option<f64>,
    size: Vec2,
    colour: Option<Color32>,
    offer: Offer<'a>,
    refused: Option<&'a str>,
}

impl<'a> SmallLane<'a> {
    /// The lane of `source`, called `name` to people and to accessibility: the last 8 s, from zero.
    pub fn new(source: &'a LaneSource, name: &'a str) -> Self {
        Self {
            source,
            name,
            span: Span::default(),
            scale: Scale::default(),
            limit: None,
            size: SIZE_DEFAULT,
            colour: None,
            offer: Offer::default(),
            refused: None,
        }
    }

    /// The time it shows.
    pub fn span(mut self, span: Span) -> Self {
        self.span = span;
        self
    }

    /// The values it reaches from and to.
    pub fn scale(mut self, scale: Scale) -> Self {
        self.scale = scale;
        self
    }

    /// A dashed line at a limit the device has, in the lane's own unit.
    pub fn limit(mut self, limit: Option<f64>) -> Self {
        self.limit = limit;
        self
    }

    /// Its size in points, the strip with the lowest and highest value included.
    pub fn size(mut self, size: Vec2) -> Self {
        self.size = size;
        self
    }

    /// The colour a person picked for the track; none is the one the timeline gives it.
    pub fn colour(mut self, colour: Option<Color32>) -> Self {
        self.colour = colour;
        self
    }

    /// What its button group and its menu offer.
    pub fn offer(mut self, offer: Offer<'a>) -> Self {
        self.offer = offer;
        self
    }

    /// Why the host has no values for it, said in place of the graph.
    pub fn refused(mut self, why: Option<&'a str>) -> Self {
        self.refused = why;
        self
    }

    /// Draws it with what `reader` read, its body through `provider`.
    pub fn show(self, ui: &mut Ui, _reader: &mut LaneReader, _provider: &mut dyn SurfaceProvider, _theme: &Theme) -> SmallLaneAnswer {
        let (_, response) = ui.allocate_exact_size(self.size, Sense::click());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Other, ui.is_enabled(), self.name));
        // TODO(TL-377): the layout, the drawing, the card, the button group and the menu
        SmallLaneAnswer {
            response,
            pointer: None,
            newest: None,
            extremes: None,
            state: self.refused.map_or(LaneState::Waiting, |why| LaneState::Refused(why.to_owned())),
            chosen: None,
        }
    }
}
