//! One lane as a small widget (TL-377): a measured value over time in a panel, drawn as the timeline draws it.
//!
//! A [SmallLane] has no ruler and no head. It names itself to accessibility, always shows the lowest and highest value of
//! those it shows with their unit, and has the value and its time under the pointer in a card. The host keeps a
//! [LaneReader] per store for all its lanes, gives what a person may choose as an [Offer], and
//! carries out and keeps what the [answer](SmallLaneAnswer) says they [chose](Chosen).

mod answer;
mod choice;
mod memory;
mod menu;
mod names;
mod paint;
mod points;
mod range;
mod strip;
mod window;

pub use answer::{Extremes, LanePoint, LaneState, SmallLaneAnswer};
pub use choice::{Choice, Chosen, Offer, Scale, Span, SpanOffer};

use std::time::Duration;

use egui::{Color32, CursorIcon, Response, Role, Sense, Ui, Vec2, WidgetInfo, vec2};
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_view::filter::LaneFilter;

use crate::lane::LaneReader;
use crate::surface::SurfaceProvider;
use crate::theme::Theme;

use memory::{Memory, Place};
use menu::Present;
use names::Names;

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
#[must_use = "a lane draws nothing until it is shown"]
pub struct SmallLane<'a> {
    source: &'a LaneSource,
    name: &'a str,
    span: Span,
    scale: Scale,
    limit: Option<f64>,
    reach: Option<f64>,
    names: Names<'a>,
    about: Option<&'a str>,
    size: Vec2,
    colour: Option<Color32>,
    filter: Option<&'a LaneFilter>,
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
            reach: None,
            names: Names::default(),
            about: None,
            size: SIZE_DEFAULT,
            colour: None,
            filter: None,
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

    /// The value a lane [from zero](Scale::FromZero) goes to at least, in its own unit, a negative one down to it: noise
    /// far below it stays a flat line. The two values said stay the lowest and highest shown.
    pub fn reach(mut self, reach: Option<f64>) -> Self {
        self.reach = reach;
        self
    }

    /// Names for exact values, such as `(0.0, "low")` and `(1.0, "high")`: said in place of the number wherever the lane
    /// says a value. A value without one stays a number.
    pub fn words(mut self, names: &'a [(f64, &'a str)]) -> Self {
        self.names = Names(names);
        self
    }

    /// A line of help on what the lane measures, under the value in the card.
    pub fn about(mut self, about: Option<&'a str>) -> Self {
        self.about = about;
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

    /// Draws it by `filter` (TL-387): what matches as it is, the rest dimmed, what is not judged yet apart from both. The
    /// lane of a number takes stretches of time. [SmallLaneAnswer::filter] says what became of it.
    pub fn filter(mut self, filter: Option<&'a LaneFilter>) -> Self {
        self.filter = filter;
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
    ///
    /// The theme's fonts must be bound: [install_fonts](crate::theme::install_fonts) answered true this frame.
    /// It asks for the next frame when its window will have moved by a pixel, and for none while nothing in it moves.
    pub fn show(self, ui: &mut Ui, reader: &mut LaneReader, provider: &mut dyn SurfaceProvider, theme: &Theme) -> SmallLaneAnswer {
        crate::marks::input(ui.ctx());
        let _marked = logweaver_marks::span!("timeline.small.frame");
        let (_, response) = ui.allocate_exact_size(self.size, Sense::click());
        let slot = memory::slot(ui, response.id);
        let kept = slot.lock().take().filter(|m| m.is_of(self.source, reader));
        let mut memory = kept.unwrap_or_else(|| Box::new(Memory::new(self.source, reader)));
        let chosen = self.show_kept(ui, &response, &mut memory, (reader, provider, theme));
        self.name(ui, &response, &memory);
        let answer = SmallLaneAnswer {
            response,
            coarse: !crate::lane::refine::coarse_of(&memory.body).is_empty(),
            pointer: memory.pointer.clone(),
            newest: memory.newest.clone(),
            extremes: memory.extremes.clone(),
            state: memory.state.clone(),
            filter: memory.filtered.as_ref().map(|f| f.state),
            chosen,
        };
        *slot.lock() = Some(memory);
        answer
    }

    /// Lays the lane out where `memory` is not up to date, draws it and takes what a person does; what they chose.
    fn show_kept(
        &self,
        ui: &Ui,
        response: &Response,
        memory: &mut Memory,
        (reader, provider, theme): (&mut LaneReader, &mut dyn SurfaceProvider, &Theme),
    ) -> Option<Chosen> {
        let rect = response.rect;
        let is_visible = ui.is_rect_visible(rect);
        let painter = ui.painter_at(rect);
        let is_menu_open = menu::is_open(response);
        let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| response.contains_pointer() && !is_menu_open);
        if let Some(why) = self.refused {
            memory.stand(LaneState::Refused(why.to_owned()));
        } else if is_visible {
            let place = Place { painter: &painter, theme, rect, pointer };
            if let Some(next) = memory.lay_out(self, reader, &place) {
                ask_for_frame(ui, next);
            }
        }
        let present = Present { scale: self.scale, span: self.span };
        let newest = memory.newest.as_ref().map(|p| p.tick);
        let (mut chosen, mut group) = (None, None);
        if is_visible {
            let mut lines = Vec::new();
            if let Some(words) = paint::instead(memory, self.source.field.as_deref()) {
                if !paint::say(&painter, theme, rect, &words) {
                    lines.push(words);
                }
            } else {
                paint::graph(ui, (&painter, theme), provider, (self, memory));
                if pointer.is_some() && memory.room.has_line {
                    let at = (memory.room.body, response.id);
                    (group, chosen) = menu::group(ui, (&painter, theme), (&self.offer, present), at);
                }
            }
            paint::focus(&painter, theme, response);
            if let Some(at) = pointer.filter(|p| group.is_none_or(|g| !g.contains(*p))) {
                let why_not = self.why_not_shown(memory.pointed);
                if self.offer.why_not_shown.is_some() && memory.pointed.is_some() && why_not.is_none() {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }
                lines.extend(paint::card_lines(memory, (reader.now(), why_not), self.about));
                paint::card(ui, theme, response, (at, &lines));
            }
        }
        let clicked = self.clicked(response, (memory.pointed, newest));
        let at = (memory.pointed, newest);
        let from_menu = menu::menu(response, theme, &mut memory.menu, (&self.offer, present), at);
        chosen.or(from_menu).or(clicked)
    }

    /// Why the moment `at` cannot be shown on the timeline; none when it can, and where the host has no timeline.
    fn why_not_shown(&self, at: Option<Tick>) -> Option<String> {
        self.offer.why_not_shown?(at?)
    }

    /// The moment a click shows: the one under the pointer, or for a key the newest value's.
    fn clicked(&self, response: &Response, (pointed, newest): (Option<Tick>, Option<Tick>)) -> Option<Chosen> {
        self.offer.why_not_shown?;
        if !response.clicked() {
            return None;
        }
        let at = if response.clicked_by(egui::PointerButton::Primary) {
            pointed
        } else {
            newest
        };
        at.filter(|_| self.why_not_shown(at).is_none()).map(Chosen::Show)
    }

    /// Says the lane to accessibility: its name, the newest value, and the lowest and highest; else how it stands.
    fn name(&self, ui: &Ui, response: &Response, memory: &Memory) {
        response.widget_info(|| {
            let words = paint::instead(memory, self.source.field.as_deref());
            let said = words.unwrap_or_else(|| {
                let newest = memory.newest.as_ref().map(|p| p.text.clone());
                let extremes = memory.extremes.as_ref().map(|e| e.text.clone());
                newest.into_iter().chain(extremes).collect::<Vec<_>>().join(", ")
            });
            WidgetInfo {
                current_text_value: Some(said),
                ..WidgetInfo::labeled(Role::Unknown, ui.is_enabled(), self.name)
            }
        });
    }
}

/// Asks for a frame `next` from now, unless nobody sees the window.
fn ask_for_frame(ui: &Ui, next: Duration) {
    if ui.input(|i| i.viewport().minimized) != Some(true) {
        ui.ctx().request_repaint_after(next);
    }
}
