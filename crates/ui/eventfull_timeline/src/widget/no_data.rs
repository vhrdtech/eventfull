//! The stretch without data under the pointer (TL-325), worded as its lane words it ([Absence](eventfull_view::absence::Absence)):
//! a hole, a band not recorded or not computed, a gap between a series' samples, or a stretch of an event lane where nothing happened.

use eventfull_core::RunId;
use eventfull_store::{Hole, HoleWhy, KeepHoleWhy, LaneTrack};
use eventfull_time::{Clock, Moment, Rounding, Tick};
use eventfull_view::absence::Absence;
use eventfull_view::arrange::{Arrangement, Hit};
use eventfull_view::events::EventLane;
use eventfull_view::holes::{HoleMark, hole_at};
use eventfull_view::no_data::{Near, NoData, NoDataCard, Pointed, Unrecorded};
use eventfull_view::series::Cut;
use eventfull_view::unrecorded::{UnrecordedMark, up_to};
use eventfull_view::{TimeAxis, ViewState};

use super::Timeline;
use super::hover::NoDataHit;
use super::list::JumpAsk;
use crate::lane::layout::LaneBody;

/// What the event before a point where nothing happened is called: both distances fit on one line of a card.
const LAST: &str = "the last";

/// What the event after it is called.
const NEXT: &str = "the next";

impl Timeline {
    /// The stretch without data under `hit` as its card; none over data, and none beside an end of the project, which has
    /// a card of its own (TL-311).
    pub(super) fn no_data_hit(&self, a: &Arrangement, (view, axis): (&ViewState, &TimeAxis), hit: &Hit) -> Option<NoDataHit> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let host = a.slots.get(slot)?.track()?;
        let (track, along) = (self.active_layer(host), f64::from(along));
        if let Some(mark) = self.hole_under(track, along) {
            return self.hole_card(track, mark, Some(along));
        }
        if self.under(a, hit).is_some() || self.at_an_end(axis, along) {
            return None;
        }
        // the card of a lane's values still says what the tracks drawn over it hold there
        let silent = |t: &LaneTrack| self.band_under(*t, along).is_some() || self.gap_under(*t, along).is_some();
        if self.request.pointed_beside.iter().all(silent) {
            if let Some(band) = self.band_under(host, along).filter(|_| silent(&track)) {
                return Some(self.band_card(track, &band, view.clock()));
            }
            if let Some(cut) = self.gap_under(track, along) {
                return self.gap_card(track, cut);
            }
        }
        self.quiet_card(track, along, view.clock())
    }

    /// The point of an event lane under `hit` where no item is, to read the items on both sides of it. None in a lane on
    /// a clock of its own: the times on its card would not be the lane's.
    pub(super) fn empty_ask(&self, a: &Arrangement, (view, axis): (&ViewState, &TimeAxis), hit: &Hit) -> Option<JumpAsk> {
        let Hit::Lane { slot, along, .. } = *hit else { return None };
        let s = a.slots.get(slot)?;
        if !self.lanes.groups.get(s.lane_group).is_none_or(|g| g.main) {
            return None;
        }
        let (track, along) = (self.active_layer(s.track()?), f64::from(along));
        self.quiet_lane(track, along)?;
        let from = view.window().tick_at(view.clock(), axis.offset_at(along), Rounding::NearestEven).ok()?;
        let from = Moment::at(from);
        Some(JumpAsk { track, from, span_bits: view.window().span().get().to_bits() })
    }

    /// The hole of `track`'s lane drawn at `along`.
    fn hole_under(&self, track: LaneTrack, along: f64) -> Option<&HoleMark> {
        let holes = match self.shown.lanes.get(&track)? {
            LaneBody::Events(lane) => &lane.holes,
            LaneBody::Series(lane) => &lane.holes,
            _ => return None,
        };
        hole_at(holes, along, crate::holes::HOLE_MIN_PX)
    }

    /// The band not recorded drawn at `along` of `track`'s lane (TL-277).
    fn band_under(&self, track: LaneTrack, along: f64) -> Option<UnrecordedMark> {
        if self.expected.waiting(&self.shown.tracks, track).is_some() {
            return None;
        }
        let marks = self.shown.unrecorded.get(&track)?;
        up_to(marks, self.marks_to())
            .filter(|m| m.along.1 - m.along.0 >= crate::unrecorded::BAND_MIN_PX)
            .find(|m| (m.along.0..=m.along.1).contains(&along))
    }

    /// The gap between two samples of the series `track` at `along`.
    fn gap_under(&self, track: LaneTrack, along: f64) -> Option<&Cut> {
        let Some(LaneBody::Series(lane)) = self.shown.lanes.get(&track) else {
            return None;
        };
        lane.cuts.iter().find(|c| (c.along0..=c.along1).contains(&along))
    }

    /// The event lane of `track`, where it was read at `along` and draws nothing there, in any of its rows.
    fn quiet_lane(&self, track: LaneTrack, along: f64) -> Option<&EventLane> {
        let lane = match self.shown.lanes.get(&track)? {
            LaneBody::Events(lane) => lane,
            LaneBody::Packets(lane) => lane.events(),
            _ => return None,
        };
        let read = !lane.rows_pending && lane.truncated_at.is_none_or(|end| along < end);
        let held = lane.dropped.is_none_or(|d| along > d.along.1);
        let empty = !lane.marks.iter().any(|m| (m.reach.0..=m.reach.1).contains(&along));
        (read && held && empty).then_some(lane)
    }

    /// The card of the hole `mark`, its ticks on `track`'s clock (TL-230).
    /// With what is left of its data at `along`, where the lane draws that.
    fn hole_card(&self, track: LaneTrack, mark: &HoleMark, along: Option<f64>) -> Option<NoDataHit> {
        let facts = self.shown.tracks.get(track)?;
        let described = self.store.described(facts.run).ok()?;
        let clock = self.shown.tracks.clock_of(facts, &described)?;
        let states = self.shown.words.get(&track).is_some_and(|w| w.states);
        let stretch = (Some(mark.span.start()), Some(mark.span.end()));
        let card = NoDataCard::hole(mark, states);
        let card = match mark.hole.why {
            HoleWhy::Dropped(h) if matches!(h.why, KeepHoleWhy::Unjudged(_)) => {
                card.with_judges(mark, &self.store.hole_judges((mark.hole.run, facts.id), h.items.0))
            }
            _ => card,
        };
        let gone = match self.shown.lanes.get(&track) {
            Some(LaneBody::Events(lane)) => Some(&lane.gone),
            Some(LaneBody::Series(lane)) => Some(&lane.gone),
            _ => None,
        };
        let said = along.zip(gone.filter(|_| mark.has_overview)).and_then(|(along, gone)| gone.said(mark, along));
        Some(self.hit(track, card.with_overview(said.as_deref()), &clock, stretch))
    }

    /// The card of the gap `cut` of the series `track`, worded as a hole its writer told.
    fn gap_card(&self, track: LaneTrack, cut: &Cut) -> Option<NoDataHit> {
        let run: RunId = self.shown.tracks.get(track)?.run;
        let hole = Hole { layer: run, run, span: cut.span, why: HoleWhy::Gap };
        let mark = HoleMark {
            along: (cut.along0, cut.along1),
            span: cut.span,
            hole,
            joined: 0,
            has_overview: false,
        };
        self.hole_card(track, &mark, None)
    }

    /// The card of the band `mark` no run recorded, or that the track's computation leaves out (TL-363), its ticks on the view's `clock`.
    fn band_card(&self, track: LaneTrack, mark: &UnrecordedMark, clock: &Clock) -> NoDataHit {
        // the end moves on while a run is written: the band is the one that starts here
        let stretch = (Some(mark.span.start()), None);
        let of = self.shown.tracks.track_of(track);
        if mark.absence == Absence::NotComputed
            && let Some(over) = self.computed.get(&of)
        {
            let entries = self.actions.as_ref().map(|entries| entries(of)).unwrap_or_default();
            let hit = self.hit(track, NoDataCard::not_computed(&over.text), clock, stretch);
            return NoDataHit {
                entries: entries.into_iter().filter(|e| e.on_empty).collect(),
                ..hit
            };
        }
        // TODO(TL-325): a host's reason why the recording stopped goes in `why`
        let unrecorded = Unrecorded { span: mark.span, why: None, before: None };
        self.hit(track, NoData::NotRecorded(unrecorded).card(clock, None), clock, stretch)
    }

    /// The card of the point at `along` of the event lane `track` where nothing happened, once the layout read the items
    /// on both sides of it; none outside the project.
    fn quiet_card(&self, track: LaneTrack, along: f64, clock: &Clock) -> Option<NoDataHit> {
        let lane = self.quiet_lane(track, along)?;
        let ask = self.request.empty.filter(|e| e.track == track)?;
        let found = self.shown.empty.as_ref().filter(|j| j.ask == ask)?.ends.as_ref().ok()?;
        let near = |name: &'static str| move |at: Tick| Near { name, at };
        // the card's times are whole ticks
        let (before, after) = (found.before.map(Moment::floor), found.after.map(Moment::floor));
        let around = (before.map(near(LAST)), after.map(near(NEXT)));
        let status = self.lights.status(self.shown.tracks.track_of(track), self.shown.statuses.get(&track));
        let run = self.shown.tracks.get(track)?.run;
        let edge = self.request.edges.iter().find(|e| e.run == run && e.clock == clock.key()).map(|e| e.at);
        let pointed = Pointed {
            tape: self.tape().map(|t| (t, self.live_edge())),
            // results past the point show it was reached where the run gives no edge
            reached: edge.max(after),
            no_events: lane.empty,
            around,
            ..Pointed::new(ask.from.floor(), &status)
        };
        let card = match pointed.why()? {
            NoData::Failed { reason } => NoDataCard::failed(reason),
            NoData::Computing { progress, reached, reaches_in } => NoData::Computing { progress, reached, reaches_in }.card(clock, None),
            NoData::NoEvents { at, computed } => NoData::NoEvents { at, computed }.card(clock, None),
            NoData::Nothing { at, computed, .. } => NoData::Nothing { at, around, computed }.card(clock, None),
            // time outside the project has no card yet; the rest was looked for before
            _ => return None,
        };
        let hit = self.hit(track, card, clock, (before, after));
        Some(NoDataHit { quiet: true, ..hit })
    }

    /// `card` over `track`'s lane, its ticks on `clock`, about the `stretch`.
    fn hit(&self, track: LaneTrack, card: NoDataCard<'static>, clock: &Clock, stretch: (Option<Tick>, Option<Tick>)) -> NoDataHit {
        NoDataHit {
            track,
            card,
            clock: clock.clone(),
            stretch,
            quiet: false,
            entries: Vec::new(),
            colour: self.colours.get(&track).map(|h| h.colour),
        }
    }
}
