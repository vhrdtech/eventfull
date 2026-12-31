//! What a small lane keeps between frames, in egui's memory under its id: its layout above all, so a frame in which
//! nothing moved lays nothing out.

use std::sync::Arc;
use std::time::Duration;

use egui::mutex::Mutex;
use egui::{Id, Painter, Pos2, Rect, Ui};
use eventfull_core::{ColourFamily, ColourHint};
use eventfull_store::{LaneTrack, TrackFacts};
use eventfull_time::{Clock, Rounding, Tick};
use eventfull_view::away::{self, Lacking};
use eventfull_view::colour::{LaneColour, LaneHue};
use eventfull_view::heatmap::HeatmapFloor;
use eventfull_view::series::{Channels, DisplayUnit};
use eventfull_view::{IdleMode, NO_SPANS, TimeAxis};

use super::menu::MenuMemory;
use super::names::Names;
use super::strip::{Room, Strip};
use super::window::{self, Shown, SpanError};
use super::{Extremes, LanePoint, LaneSource, LaneState, SmallLane, points, range};
use crate::kept::Kept;
use crate::lane::layout::{DecodersRef, LaneAsk, LaneBody, LaneFrame};
use crate::lane::shade::Filtered;
use crate::lane::{Found, Laid, LaneReader, Turn};
use crate::theme::Theme;

/// Layouts of one frame at most: the second where the first one's numbers need a wider strip.
const PASSES_MAX: usize = 2;

/// Where egui's memory keeps a lane. A frame takes the lane out, so no lock is held while it draws.
pub(super) type Slot = Arc<Mutex<Option<Box<Memory>>>>;

/// The slot of the lane `id`.
pub(super) fn slot(ui: &Ui, id: Id) -> Slot {
    ui.data_mut(|d| Arc::clone(d.get_temp_mut_or_default::<Slot>(id)))
}

/// A lane between two frames.
pub(super) struct Memory {
    source: LaneSource,
    clock: Clock,
    decoders: DecodersRef,
    track: Option<LaneTrack>,
    axis: Option<TimeAxis>,
    /// The window its body shows; none before its first layout.
    shown: Option<Shown>,
    /// Its layout.
    pub body: LaneBody,
    /// What it lacks, its bytes on another PC; None where it is whole (TL-378).
    pub lacking: Option<Lacking>,
    /// What the painter of its body keeps.
    pub painted: Kept,
    /// The strip with the lowest and highest value.
    pub strip: Strip,
    /// Where its parts lie.
    pub room: Room,
    /// The colour the timeline gives its track.
    pub hue: Option<LaneHue>,
    /// How it stood when last laid out.
    pub state: LaneState,
    /// Its newest value.
    pub newest: Option<LanePoint>,
    /// The time under the pointer.
    pub pointed: Option<Tick>,
    /// The value there.
    pub pointer: Option<LanePoint>,
    /// The names of values its texts were written with.
    names: Vec<(f64, String)>,
    /// The lowest and highest value it shows, as numbers.
    values: Option<(f64, f64)>,
    /// Them as it writes them.
    pub extremes: Option<Extremes>,
    /// What its filter says of the body.
    pub filtered: Option<Filtered>,
    /// Its menu.
    pub menu: MenuMemory,
}

/// What a layout is made with beside the lane itself.
pub(super) struct Place<'a> {
    pub painter: &'a Painter,
    pub theme: &'a Theme,
    /// The whole lane, in points.
    pub rect: Rect,
    /// The pointer, while it is on the lane.
    pub pointer: Option<Pos2>,
}

impl Memory {
    /// A lane of `source` not laid out yet, read through `reader`.
    pub(super) fn new(source: &LaneSource, reader: &LaneReader) -> Self {
        Self {
            source: source.clone(),
            clock: reader.clock().clone(),
            decoders: DecodersRef(Arc::clone(reader.decoders())),
            track: None,
            axis: None,
            shown: None,
            body: LaneBody::default(),
            lacking: None,
            painted: Kept::default(),
            strip: Strip::default(),
            room: Room::default(),
            hue: None,
            state: LaneState::Waiting,
            newest: None,
            pointed: None,
            pointer: None,
            names: Vec::new(),
            values: None,
            extremes: None,
            filtered: None,
            menu: MenuMemory::default(),
        }
    }

    /// Whether it draws `source` on the clock of `reader`: a lane of another source starts anew.
    pub(super) fn is_of(&self, source: &LaneSource, reader: &LaneReader) -> bool {
        self.source == *source && self.clock == *reader.clock()
    }

    /// Forgets what it showed: its host refuses it, or its track has no graph.
    pub(super) fn stand(&mut self, state: LaneState) {
        (self.newest, self.pointed, self.pointer) = (None, None, None);
        (self.values, self.extremes) = (None, None);
        self.lacking = None;
        self.filtered = None;
        self.state = state;
    }

    /// The track found for its source.
    pub(super) fn track(&self) -> Option<LaneTrack> {
        self.track
    }

    /// Seconds a point of it spans.
    pub(super) fn s_per_px(&self) -> f64 {
        self.axis.as_ref().map_or(0.0, TimeAxis::s_per_px)
    }

    /// The clock its ticks count.
    pub(super) fn clock(&self) -> &Clock {
        &self.clock
    }

    /// Where `tick` lies along its body, in points from its start.
    pub(super) fn along(&self, tick: Tick) -> Option<f64> {
        let axis = self.axis.as_ref()?;
        axis.along_at(axis.offset_of(&self.clock, tick)?)
    }

    /// Lays `lane` out in `place` with what `reader` read, and says when the next frame is due; none while nothing moves.
    pub(super) fn lay_out(&mut self, lane: &SmallLane<'_>, reader: &mut LaneReader, place: &Place<'_>) -> Option<Duration> {
        let track = match reader.find(&self.source) {
            Found::Lane(track) => track,
            Found::Waiting => {
                self.stand(LaneState::Waiting);
                self.lacking = reader.lacking().cloned();
                return None;
            }
            Found::NoField => return self.stop(LaneState::NoField),
            Found::NotANumber => return self.stop(LaneState::NotANumber),
            Found::Failed(why) => return self.stop(LaneState::Failed(why)),
        };
        let Some(now) = reader.now() else {
            return self.stop(LaneState::Waiting);
        };
        if self.track != Some(track) {
            (self.track, self.body, self.hue) = (Some(track), LaneBody::default(), None);
        }
        if !lane.names.are(&self.names) {
            // every text is written again
            (self.names, self.body, self.strip) = (lane.names.to_kept(), LaneBody::default(), Strip::default());
        }
        if self.hue.is_none() {
            self.hue = reader.facts(track).map(hue);
        }
        if !Arc::ptr_eq(&self.decoders.0, reader.decoders()) {
            self.decoders = DecodersRef(Arc::clone(reader.decoders()));
        }
        let ppp = place.painter.pixels_per_point();
        let line_px = super::strip::line_px(place.painter, place.theme);
        let mut next = None;
        for _ in 0..PASSES_MAX {
            self.room = self.strip.room(place.rect, (line_px, ppp));
            match self.pass(lane, reader, place, (track, now)) {
                Ok(shown) => next = shown.next,
                Err(why) => return self.stop(LaneState::Failed(why)),
            }
            if self.strip.room(place.rect, (line_px, ppp)) == self.room {
                break;
            }
        }
        if reader.pending() {
            return Some(Duration::ZERO);
        }
        // with no value left in the window it shows the same however far it moves
        next.filter(|_| self.values.is_some() || self.state == LaneState::Live)
    }

    fn stop(&mut self, state: LaneState) -> Option<Duration> {
        self.stand(state);
        None
    }

    /// Lays the body out in [Self::room]; the reason where it does not read.
    fn pass(
        &mut self,
        lane: &SmallLane<'_>,
        reader: &mut LaneReader,
        place: &Place<'_>,
        (track, now): (LaneTrack, Tick),
    ) -> Result<Shown, String> {
        let (body, ppp) = (self.room.body, place.painter.pixels_per_point());
        let pixels = (body.width() * ppp).round() as u32;
        let len_px = f64::from(pixels) / f64::from(ppp);
        let shown = window::shown(&self.clock, (lane.span, now), (pixels, len_px)).map_err(|e| e.to_string())?;
        self.renew_axis(&shown).map_err(|e| e.to_string())?;
        let axis = self.axis.as_ref().ok_or_else(|| SpanError::NoRoom.to_string())?;
        let written_to = reader.written_to(track);
        self.pointed = place.pointer.filter(|p| body.contains(*p)).and_then(|p| {
            let offset = axis.offset_at(f64::from(p.x - body.left()));
            let tick = axis.anchor().tick_at(&self.clock, offset, Rounding::NearestEven)?;
            Some(tick.min(shown.at))
        });

        let (value, follow) = range::asked(lane.scale, lane.limit);
        let mut ask = LaneAsk::of(track, None, HeatmapFloor::default());
        ask.across_px = body.height();
        (ask.auto, ask.with_zero, ask.follow) = (value.auto, value.with_zero, follow);
        ask.channels = Channels::Overlay;

        let font = place.theme.label_font();
        let line_px = place.painter.ctx().fonts_mut(|f| f.row_height(&font));
        let frame = LaneFrame {
            pixels_per_point: ppp,
            cursor: Some(window::newest_at(&self.clock, (shown.at, written_to), axis.s_per_px())),
            pointed: self.pointed.map(|tick| (track, tick)),
            ..LaneFrame::still(&self.clock, &self.decoders, f64::from(line_px))
        };
        let width = |text: &str| {
            let laid_out = place.painter.layout_no_wrap(text.to_owned(), font.clone(), egui::Color32::PLACEHOLDER);
            f64::from(laid_out.size().x)
        };
        let turn = if place.pointer.is_some() { Turn::Now } else { Turn::MayWait };
        let laid = reader
            .lay_out((&ask, &value), (frame, axis, turn), &width, &mut self.body)
            .map_err(|e| e.to_string())?;
        if let (Laid::Later, Some(was)) = (laid, self.shown) {
            // the pointer and the ages are read on the time the body shows
            self.renew_axis(&was).map_err(|e| e.to_string())?;
            self.filter(lane, reader, (track, false));
            return Ok(was);
        }
        let is_anew = laid == Laid::Anew;
        self.shown = Some(shown);
        self.lacking = reader.lacking().cloned();
        if laid == Laid::Anew {
            self.absorb((reader.unit(track), lane.names), place, &shown);
        } else if let Some(lacking) = &self.lacking {
            // the body is an older one: what it held at the pointer was read there for another moment
            let text = away::words(lacking.why);
            self.pointer = self.pointed.map(|tick| LanePoint { tick, value: None, text: text.to_owned() });
        }
        if let (LaneBody::Series(series), Some(values)) = (&mut self.body, self.values) {
            range::rescale(series, range::drawn(values, lane.scale, (lane.limit, lane.reach)));
        }
        self.filter(lane, reader, (track, is_anew));
        Ok(shown)
    }

    /// Reads the filter of `lane` against the body along the axis it is drawn on; what the lane shows only where it was
    /// laid out anew.
    fn filter(&mut self, lane: &SmallLane<'_>, reader: &mut LaneReader, (track, is_anew): (LaneTrack, bool)) {
        let (Some(filter), Some(axis)) = (lane.filter, &self.axis) else {
            self.filtered = None;
            return;
        };
        reader.filter((track, filter, is_anew), (axis, &self.body), &mut self.filtered);
    }

    fn renew_axis(&mut self, shown: &Shown) -> Result<(), SpanError> {
        let (window, viewport) = (shown.window, shown.viewport);
        match &mut self.axis {
            Some(axis) => axis.renew(&self.clock, window, viewport, NO_SPANS, IdleMode::TrueTime)?,
            None => self.axis = Some(TimeAxis::new(&self.clock, window, viewport, NO_SPANS, IdleMode::TrueTime)?),
        }
        Ok(())
    }

    /// Takes the values out of a body just laid out. The cursor and the pointer are taken from it: the lane draws them in
    /// its own way.
    fn absorb(&mut self, (unit, names): (DisplayUnit<'_>, Names<'_>), place: &Place<'_>, shown: &Shown) {
        let LaneBody::Series(series) = &mut self.body else {
            (self.newest, self.values, self.extremes) = (None, None, None);
            self.pointer = self.pointed.map(|tick| LanePoint { tick, value: None, text: String::new() });
            self.strip.clear();
            self.state = LaneState::Live;
            return;
        };
        let (edge, hover) = (series.cursor.take(), series.hover.take());
        let len_px = shown.viewport.len_px();
        let is_old = edge.as_ref().is_none_or(|c| points::is_in_a_hole(series, c.along));
        let newest = edge.and_then(|c| points::value_at(series, &c, names));
        let is_old = is_old || newest.is_none();
        let laid_out = series.axis.map(|axis| axis.range);
        // a window that goes on after the last value still shows it
        let last = || {
            let (axis, clock) = (self.axis.as_ref()?, &self.clock);
            let tick_at = |along| axis.anchor().tick_at(clock, axis.offset_at(along), Rounding::NearestEven);
            points::last_shown(series, len_px, (laid_out?, unit, names), tick_at)
        };
        self.newest = newest.or_else(last).or_else(|| self.newest.take());
        self.values = range::extremes(series);
        self.state = match (is_old, self.newest.is_some() || self.values.is_some()) {
            (false, _) => LaneState::Live,
            (true, true) => LaneState::Quiet,
            (true, false) => LaneState::Waiting,
        };
        self.pointer = hover.map(|c| {
            points::value_at(series, &c, names).unwrap_or_else(|| LanePoint {
                tick: c.tick,
                value: None,
                text: points::why_none(series, c.along),
            })
        });
        self.extremes = self.values.zip(laid_out).map(|(values, range)| {
            let (height, at) = (place.rect.height(), shown.at);
            self.strip
                .take((place.painter, place.theme), values, (range, unit, names), (height, at, shown.ticks))
        });
        if self.extremes.is_none() {
            self.strip.clear();
        }
    }
}

/// The colour the timeline gives the track of `facts` before it tells its neighbours apart.
fn hue(facts: &TrackFacts) -> LaneHue {
    let named = || {
        let name = facts.path.last().map_or("", String::as_str);
        ColourHint::named(ColourFamily::Neutral, name)
    };
    LaneHue {
        colour: LaneColour::of_hint(facts.hints.colour.unwrap_or_else(named)),
        axes: true,
    }
}
