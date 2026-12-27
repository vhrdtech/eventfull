//! The lanes' not recording marks (TL-277), and the not computed ones of a lane over a span (TL-363): laid out per
//! lane, and held to the host's time now.

use std::collections::BTreeMap;
use std::sync::Arc;

use eventfull_store::{LaneTrack, LayerPlace, Tracks};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::TimeAxis;
use eventfull_view::absence::Absence;
use eventfull_view::status::StoreFacts;
use eventfull_view::tape::Tape;
use eventfull_view::unrecorded::{Recorded, UnrecordedMark};

use super::Timeline;
use super::list::Request;
use crate::lane::reads::Readers;
use crate::lane::routes::Routes;

/// What the runs of a lane recorded and the stretches between, refilled per lane (TL-277).
pub(crate) type UnrecordedScratch = (Vec<Recorded>, Vec<TickSpan>);

/// The span a lane's track is computed over alone (TL-363).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComputedOver {
    /// The span, on the view's clock.
    pub span: TickSpan,
    /// The span as the host's texts name it, `20:46:18.1, 1.26 s`: the card over the rest of the lane says it.
    pub text: String,
}

impl Timeline {
    /// Sets the lanes whose tracks are computed over a span alone, from the next frame on (TL-363): what lies outside it
    /// within the project is marked not computed, with a card that carries the host's entries for it
    /// ([`LaneAction::on_empty`](super::LaneAction::on_empty)). A computed track left out marks nothing.
    pub fn set_computed_over(&mut self, computed: BTreeMap<LaneTrack, ComputedOver>) {
        self.computed = computed;
    }

    /// Sets the host's time now on the view's clock, from the next frame on: while a run is being
    /// written, the lanes whose tracks stopped mark not recording up to it (TL-277). None marks up to the frame's run
    /// end. Once every run stopped, the marks and the lanes end where the last run did (TL-311).
    pub fn set_now(&mut self, now: Option<Tick>) {
        self.now = now;
    }

    /// The stretches of `track`'s lane the last frame marked not recording, or not computed, in order along the axis,
    /// held to the host's now; empty for a lane it marked none in.
    pub fn unrecorded(&self, track: impl Into<LaneTrack>) -> Vec<UnrecordedMark> {
        let marks = self.shown.unrecorded.get(&track.into()).map_or(&[][..], Vec::as_slice);
        eventfull_view::unrecorded::up_to(marks, self.marks_to()).collect()
    }
}

/// Fills `out` with the stretches of each lane `r` asks for on the view's axis that no run of its track recorded
/// (TL-277): within the project's `tape` (TL-311), with no end while a run is being written and the host gives its now. A track on
/// another clock is taken through its route of `routes` to the view's. A lane of a run pinned, on an axis of its own,
/// without a route or of a track computed from others (`statuses`) marks none, but one computed over a span alone is
/// marked not computed outside it (TL-363). A warm frame allocates nothing: each
/// lane's marks are refilled in place.
pub(crate) fn unrecorded(
    (readers, tracks, statuses): (&Readers, &Tracks, &BTreeMap<LaneTrack, StoreFacts>),
    (r, axis, tape): (&Request, &TimeAxis, Option<Tape>),
    routes: &mut Routes,
    (out, (recorded, gaps)): (&mut BTreeMap<LaneTrack, Vec<UnrecordedMark>>, &mut UnrecordedScratch),
) {
    out.retain(|t, _| r.lanes.iter().any(|a| a.track == *t));
    out.values_mut().for_each(Vec::clear);
    let Some(tape) = tape else { return };
    let to = if tape.live && r.to_now { Tick(i64::MAX) } else { tape.end(r.end) };
    let Some(within) = TickSpan::new(tape.from, to) else { return };
    let Some(aff) = axis.anchor().same_clock(&r.clock) else { return };
    for ask in r.lanes.iter().filter(|a| a.clock.is_none() && a.track.run.is_none()) {
        let Some(facts) = tracks.stored(ask.track) else { continue };
        if let Some((_, span)) = r.computed.iter().find(|(t, _)| *t == tracks.track_of(ask.track)) {
            recorded.clear();
            recorded.push(Recorded { from: span.start(), to: Some(span.end()) });
            eventfull_view::unrecorded::spans(recorded, within, gaps);
            eventfull_view::unrecorded::marks((gaps, Absence::NotComputed), axis, &aff, out.entry(ask.track).or_default());
            continue;
        }
        let Ok(map) = routes.get(tracks.clock_graph(), facts.run, facts.clock, r.clock.key()) else {
            continue;
        };
        if r.instead.iter().any(|(t, _)| *t == ask.track) || statuses.get(&ask.track).is_some_and(|f| f.derived) {
            continue;
        }
        readers.recorded(facts, recorded);
        if let Some(map) = map {
            let place = LayerPlace::new(Arc::clone(map));
            for r in recorded.iter_mut() {
                *r = r.placed(|t| Tick(place.bound(t.0)));
            }
        }
        eventfull_view::unrecorded::spans(recorded, within, gaps);
        if gaps.is_empty() && !out.contains_key(&ask.track) {
            continue;
        }
        eventfull_view::unrecorded::marks((gaps, Absence::NotRecording), axis, &aff, out.entry(ask.track).or_default());
    }
}
